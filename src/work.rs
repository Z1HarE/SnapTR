//! Распознавание (встроенный OCR Windows) и перевод без ключей.
use windows::{
    core::*, Foundation::Uri, Globalization::Language, Graphics::Imaging::*, Media::Ocr::OcrEngine,
    Security::Cryptography::CryptographicBuffer, Web::Http::HttpClient,
};

#[derive(Debug)]
pub struct RecognizedText {
    pub text: String,
}

fn text_chunks(text: &str, max_chars: usize) -> impl Iterator<Item = &str> + '_ {
    let max_chars = max_chars.max(1);
    let mut start = 0;
    std::iter::from_fn(move || {
        if start >= text.len() {
            return None;
        }
        let end = text[start..]
            .char_indices()
            .nth(max_chars)
            .map(|(offset, _)| start + offset)
            .unwrap_or(text.len());
        let chunk = &text[start..end];
        start = end;
        Some(chunk)
    })
}

fn recognized_text(result: windows::Media::Ocr::OcrResult) -> Result<RecognizedText> {
    let mut text = String::new();
    for line in result.Lines()? {
        let line_text = line.Text()?.to_string();
        if line_text.trim().is_empty() {
            continue;
        }
        text.push_str(&line_text);
        text.push('\n');
    }
    Ok(RecognizedText {
        text: text.trim().to_string(),
    })
}

pub fn ocr(px: &[u8], w: i32, h: i32, mode: &str) -> Result<RecognizedText> {
    let buf = CryptographicBuffer::CreateFromByteArray(px)?;
    let bmp = SoftwareBitmap::CreateCopyFromBuffer(&buf, BitmapPixelFormat::Bgra8, w, h)?;
    if mode != "auto" {
        // "windows" — язык из профиля пользователя, иначе конкретный тег
        let engine = if mode == "windows" {
            OcrEngine::TryCreateFromUserProfileLanguages()?
        } else {
            OcrEngine::TryCreateFromLanguage(&Language::CreateLanguage(&HSTRING::from(mode))?)?
        };
        return recognized_text(engine.RecognizeAsync(&bmp)?.get()?);
    }
    // Пробуем все установленные языки OCR и выбираем подходящий по алфавиту
    let mut latin = RecognizedText {
        text: String::new(),
    };
    let mut cyr = RecognizedText {
        text: String::new(),
    };
    let mut other = RecognizedText {
        text: String::new(),
    };
    for lang in OcrEngine::AvailableRecognizerLanguages()? {
        let tag = lang.LanguageTag()?.to_string();
        let recognized = recognized_text(
            OcrEngine::TryCreateFromLanguage(&lang)?
                .RecognizeAsync(&bmp)?
                .get()?,
        )?;
        let (mut letters, mut cyrillic, mut cjk) = (0, 0, 0);
        for character in recognized.text.chars() {
            letters += usize::from(character.is_alphabetic());
            cyrillic += usize::from(('\u{400}'..='\u{4ff}').contains(&character));
            cjk += usize::from(character >= '\u{3040}');
        }
        if ["ru", "uk", "be", "bg", "sr-Cyrl"]
            .iter()
            .any(|p| tag.starts_with(p))
        {
            if cyrillic * 2 > letters && cyr.text.is_empty() {
                cyr = recognized;
            }
        } else if ["zh", "ja", "ko"].iter().any(|p| tag.starts_with(p)) {
            if cjk * 2 > letters {
                other = recognized;
            }
        } else if recognized.text.len() > latin.text.len()
            || (tag.starts_with("en") && !recognized.text.is_empty())
        {
            latin = recognized;
        }
    }
    let best = if !other.text.is_empty() {
        other
    } else if !cyr.text.is_empty() {
        cyr
    } else {
        latin
    };
    Ok(best)
}

/// Бесплатный неофициальный адрес Google Translate, ключ не нужен.
pub fn translate(text: &str, to: &str) -> Result<String> {
    let http = HttpClient::new()?;
    let mut out = String::new();
    // Длинный текст отправляем частями, чтобы URL не был слишком длинным
    for part in text_chunks(text, 1000) {
        let q = Uri::EscapeComponent(&HSTRING::from(part))?;
        let url = format!("https://translate.googleapis.com/translate_a/single?client=gtx&sl=auto&tl={to}&dt=t&q={q}");
        let body = http
            .GetStringAsync(&Uri::CreateUri(&HSTRING::from(url))?)?
            .get()?
            .to_string();
        let v: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
        for s in v[0].as_array().into_iter().flatten() {
            out += s[0].as_str().unwrap_or("");
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::text_chunks;

    #[test]
    fn translation_chunking_limits_characters_without_splitting_utf8() {
        let input = format!("{}{}{}", "а".repeat(1000), "🙂", "б");
        let chunks = text_chunks(&input, 1000).collect::<Vec<_>>();

        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0], "а".repeat(1000));
        assert_eq!(chunks[1], "🙂б");
    }

    #[test]
    fn translation_chunking_handles_empty_text_and_zero_limit() {
        assert_eq!(text_chunks("", 5).count(), 0);
        assert_eq!(text_chunks("аб", 0).collect::<Vec<_>>(), ["а", "б"]);
    }
}
