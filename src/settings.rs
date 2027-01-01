use std::cell::Cell;
use windows::{
    core::*,
    Media::Ocr::OcrEngine,
    Win32::{
        Foundation::*,
        Globalization::GetUserDefaultLocaleName,
        Graphics::{Dwm::*, Gdi::*},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::*, HiDpi::GetDpiForSystem, Input::KeyboardAndMouse::*, WindowsAndMessaging::*,
        },
    },
};
const COLOR_NAVY: COLORREF = COLORREF(0x00312820);
const COLOR_ACCENT: COLORREF = COLORREF(0x00d4872e);
const COLOR_CANVAS: COLORREF = COLORREF(0x0027221f);
const COLOR_PANEL: COLORREF = COLORREF(0x00332e2a);
const COLOR_TEXT: COLORREF = COLORREF(0x00f4f1ee);
const COLOR_MUTED: COLORREF = COLORREF(0x00b4aa9f);

const TARGETS: [(&str, &str); 9] = [
    ("windows", "Как язык Windows"),
    ("ru", "Русский"),
    ("en", "English"),
    ("et", "Eesti"),
    ("de", "Deutsch"),
    ("fr", "Français"),
    ("es", "Español"),
    ("uk", "Українська"),
    ("zh-CN", "中文"),
];

pub struct Config {
    pub target: String,
    pub ocr: String,
    pub key: u16,
}
impl Config {
    pub fn target_code(&self) -> String {
        if self.target != "windows" {
            return self.target.clone();
        }
        let mut b = [0u16; 85];
        unsafe {
            GetUserDefaultLocaleName(&mut b);
        }
        let s = String::from_utf16_lossy(&b);
        let code: String = s.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
        match code.as_str() {
            "" => "en".into(),
            "zh" => "zh-CN".into(),
            _ => code,
        }
    }
}
fn path() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default())
        .join("SnapTr")
        .join("settings.txt")
}
pub fn load() -> Config {
    let s = std::fs::read_to_string(path()).unwrap_or_default();
    let mut l = s.lines();
    Config {
        target: l.next().unwrap_or("windows").into(),
        ocr: l.next().unwrap_or("windows").into(),
        // младший байт — клавиша, старший — Shift=1, Ctrl=2, Alt=4; по умолчанию Ctrl+Shift+Q
        key: l
            .next()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0x0300 | 'Q' as u16),
    }
}
pub unsafe fn register(main: HWND, c: &Config) -> bool {
    let f = c.key >> 8;
    let mut m = MOD_NOREPEAT;
    if f & 1 != 0 {
        m |= MOD_SHIFT;
    }
    if f & 2 != 0 {
        m |= MOD_CONTROL;
    }
    if f & 4 != 0 {
        m |= MOD_ALT;
    }
    let _ = UnregisterHotKey(main, 1);
    RegisterHotKey(main, 1, m, (c.key & 0xff) as u32).is_ok()
}

thread_local! {
    static WIN: Cell<isize> = Cell::new(0); static MAIN: Cell<isize> = Cell::new(0);
    static BODY_FONT: Cell<isize> = Cell::new(0); static TITLE_FONT: Cell<isize> = Cell::new(0);
    static CANVAS_BRUSH: Cell<isize> = Cell::new(0); static PANEL_BRUSH: Cell<isize> = Cell::new(0);
}
fn hw(v: isize) -> HWND {
    HWND(v as *mut _)
}

fn ocr_langs() -> Vec<(String, String)> {
    let mut v = vec![
        ("windows".to_string(), "По языку Windows".to_string()),
        ("auto".into(), "Авто: все установленные".into()),
    ];
    if let Ok(list) = OcrEngine::AvailableRecognizerLanguages() {
        for l in list {
            if let (Ok(t), Ok(n)) = (l.LanguageTag(), l.DisplayName()) {
                v.push((t.to_string(), n.to_string()));
            }
        }
    }
    v
}

unsafe fn child(
    parent: HWND,
    class: PCWSTR,
    text: &str,
    style: u32,
    id: usize,
    bounds: [i32; 4],
) -> HWND {
    let [x, y, w, h] = bounds;
    let k = |v: i32| v * GetDpiForSystem() as i32 / 96;
    let t: Vec<u16> = text.encode_utf16().chain([0]).collect();
    let c = CreateWindowExW(
        Default::default(),
        class,
        PCWSTR(t.as_ptr()),
        WS_CHILD | WS_VISIBLE | WINDOW_STYLE(style),
        k(x),
        k(y),
        k(w),
        k(h),
        parent,
        HMENU(id as *mut _),
        None,
        None,
    )
    .unwrap();
    SendMessageW(c, WM_SETFONT, WPARAM(BODY_FONT.get() as usize), LPARAM(1));
    c
}
unsafe fn combo(parent: HWND, id: usize, y: i32, items: &[String], selected: usize) {
    let c = child(
        parent,
        w!("COMBOBOX"),
        "",
        CBS_DROPDOWNLIST as u32 | WS_TABSTOP.0 | WS_VSCROLL.0,
        id,
        [28, y, 450, 32],
    );
    for s in items {
        let t: Vec<u16> = s.encode_utf16().chain([0]).collect();
        SendMessageW(c, CB_ADDSTRING, WPARAM(0), LPARAM(t.as_ptr() as isize));
    }
    SendMessageW(c, CB_SETCURSEL, WPARAM(selected), LPARAM(0));
}

unsafe fn draw_text(
    dc: HDC,
    text: &str,
    rect: RECT,
    font: isize,
    color: COLORREF,
    format: DRAW_TEXT_FORMAT,
) {
    let old = SelectObject(dc, HGDIOBJ(font as *mut _));
    let _ = SetTextColor(dc, color);
    let _ = SetBkMode(dc, TRANSPARENT);
    let mut value: Vec<u16> = text.encode_utf16().chain([0]).collect();
    let mut bounds = rect;
    let _ = DrawTextW(dc, &mut value, &mut bounds, format | DT_NOPREFIX);
    let _ = SelectObject(dc, old);
}

pub unsafe fn open(main: HWND) {
    if IsWindow(hw(WIN.get())).as_bool() {
        let _ = SetForegroundWindow(hw(WIN.get()));
        return;
    }
    MAIN.set(main.0 as isize);
    if CANVAS_BRUSH.get() == 0 {
        CANVAS_BRUSH.set(CreateSolidBrush(COLOR_CANVAS).0 as isize);
        PANEL_BRUSH.set(CreateSolidBrush(COLOR_PANEL).0 as isize);
    }
    let _ = InitCommonControlsEx(&INITCOMMONCONTROLSEX {
        dwSize: 8,
        dwICC: ICC_HOTKEY_CLASS,
    });
    let inst: HINSTANCE = GetModuleHandleW(None).unwrap().into();
    RegisterClassW(&WNDCLASSW {
        lpfnWndProc: Some(proc),
        hInstance: inst,
        lpszClassName: w!("SnapSettings"),
        hIcon: LoadIconW(inst, PCWSTR(1 as *const u16)).unwrap_or_default(),
        hbrBackground: HBRUSH(GetStockObject(WHITE_BRUSH).0),
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap(),
        ..Default::default()
    });
    let k = |v: i32| v * GetDpiForSystem() as i32 / 96;
    let h = CreateWindowExW(
        WS_EX_TOPMOST,
        w!("SnapSettings"),
        w!("SnapTr 1.0.0 — настройки"),
        WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
        k(200),
        k(160),
        k(560),
        k(500),
        None,
        None,
        inst,
        None,
    )
    .unwrap();
    let enabled = BOOL(1);
    let _ = DwmSetWindowAttribute(
        h,
        DWMWA_USE_IMMERSIVE_DARK_MODE,
        &enabled as *const _ as *const std::ffi::c_void,
        std::mem::size_of_val(&enabled) as u32,
    );
    WIN.set(h.0 as isize);
    let body_font = CreateFontW(-16, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, w!("Segoe UI"));
    let title_font = CreateFontW(-27, 0, 0, 0, 600, 0, 0, 0, 1, 0, 0, 5, 0, w!("Segoe UI"));
    BODY_FONT.set(body_font.0 as isize);
    TITLE_FONT.set(title_font.0 as isize);
    let c = load();
    child(
        h,
        w!("STATIC"),
        "Горячая клавиша выделения",
        0,
        0,
        [28, 128, 450, 22],
    );
    let hk = child(
        h,
        w!("msctls_hotkey32"),
        "",
        WS_BORDER.0 | WS_TABSTOP.0,
        10,
        [28, 154, 450, 32],
    );
    SendMessageW(hk, WM_USER + 1, WPARAM(c.key as usize), LPARAM(0));
    child(
        h,
        w!("STATIC"),
        "Язык распознавания текста",
        0,
        0,
        [28, 206, 450, 22],
    );
    let langs = ocr_langs();
    let i = langs.iter().position(|l| l.0 == c.ocr).unwrap_or(0);
    combo(
        h,
        11,
        232,
        &langs.iter().map(|l| l.1.clone()).collect::<Vec<_>>(),
        i,
    );
    child(h, w!("STATIC"), "Язык перевода", 0, 0, [28, 284, 450, 22]);
    let i = TARGETS.iter().position(|l| l.0 == c.target).unwrap_or(0);
    combo(h, 12, 310, &TARGETS.map(|l| l.1.to_string()), i);
    child(
        h,
        w!("BUTTON"),
        "Сохранить настройки",
        WS_TABSTOP.0 | BS_OWNERDRAW as u32,
        1,
        [28, 390, 250, 38],
    );
    child(
        h,
        w!("BUTTON"),
        "Отмена",
        WS_TABSTOP.0 | BS_OWNERDRAW as u32,
        2,
        [294, 390, 184, 38],
    );
}

pub unsafe fn dialog_message(msg: &MSG) -> bool {
    IsWindow(hw(WIN.get())).as_bool() && IsDialogMessageW(hw(WIN.get()), msg).as_bool()
}

unsafe fn save(h: HWND) {
    let get = |id: i32, m: u32| {
        SendMessageW(GetDlgItem(h, id).unwrap(), m, WPARAM(0), LPARAM(0))
            .0
            .max(0) as usize
    };
    let c = Config {
        key: get(10, WM_USER + 2) as u16,
        ocr: ocr_langs()
            .get(get(11, CB_GETCURSEL))
            .map(|l| l.0.clone())
            .unwrap_or("windows".into()),
        target: TARGETS[get(12, CB_GETCURSEL).min(8)].0.into(),
    };
    let main = hw(MAIN.get());
    if c.key & 0xff == 0 || !register(main, &c) {
        register(main, &load());
        MessageBoxW(
            h,
            w!("Эта комбинация занята или пуста. Выберите другую."),
            w!("SnapTr"),
            MB_OK,
        );
        return;
    }
    let p = path();
    let res = std::fs::create_dir_all(p.parent().unwrap())
        .and_then(|_| std::fs::write(&p, format!("{}\n{}\n{}", c.target, c.ocr, c.key)));
    if res.is_err() {
        MessageBoxW(
            h,
            w!("Не удалось сохранить файл настроек."),
            w!("SnapTr"),
            MB_OK,
        );
        return;
    }
    let _ = DestroyWindow(h);
}

unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_ERASEBKGND => return LRESULT(1),
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
            let dc = HDC(w.0 as *mut _);
            let _ = SetTextColor(dc, COLOR_TEXT);
            let canvas = m == WM_CTLCOLORSTATIC;
            let _ = SetBkColor(dc, if canvas { COLOR_CANVAS } else { COLOR_PANEL });
            let brush = if canvas {
                CANVAS_BRUSH.get()
            } else {
                PANEL_BRUSH.get()
            };
            return LRESULT(brush);
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(h, &mut ps);
            let mut client = RECT::default();
            let _ = GetClientRect(h, &mut client);
            let canvas = HBRUSH(CANVAS_BRUSH.get() as *mut _);
            FillRect(dc, &client, canvas);
            let header = RECT {
                left: 0,
                top: 0,
                right: client.right,
                bottom: 104,
            };
            let navy = CreateSolidBrush(COLOR_NAVY);
            FillRect(dc, &header, navy);
            let _ = DeleteObject(HGDIOBJ(navy.0 as *mut _));
            let accent = RECT {
                left: 0,
                top: 102,
                right: client.right,
                bottom: 104,
            };
            let blue = CreateSolidBrush(COLOR_ACCENT);
            FillRect(dc, &accent, blue);
            let _ = DeleteObject(HGDIOBJ(blue.0 as *mut _));
            draw_text(
                dc,
                "SnapTr",
                RECT {
                    left: 28,
                    top: 20,
                    right: 480,
                    bottom: 58,
                },
                TITLE_FONT.get(),
                COLOR_TEXT,
                DT_LEFT | DT_VCENTER,
            );
            draw_text(
                dc,
                "Параметры распознавания и перевода",
                RECT {
                    left: 28,
                    top: 58,
                    right: 500,
                    bottom: 90,
                },
                BODY_FONT.get(),
                COLOR_MUTED,
                DT_LEFT | DT_VCENTER,
            );
            let _ = EndPaint(h, &ps);
            return LRESULT(0);
        }
        WM_DRAWITEM if l.0 != 0 => {
            let item = &mut *(l.0 as *mut DRAWITEMSTRUCT);
            let primary = item.CtlID == 1;
            let selected = item.itemState.0 & ODS_SELECTED.0 != 0;
            let fill = if primary && selected {
                COLORREF(0x009e6520)
            } else if primary {
                COLOR_ACCENT
            } else if selected {
                COLORREF(0x00413b35)
            } else {
                COLOR_PANEL
            };
            let text = if primary {
                COLORREF(0x00ffffff)
            } else {
                COLOR_TEXT
            };
            let outline = if primary {
                COLOR_ACCENT
            } else {
                COLORREF(0x004a423b)
            };
            let brush = CreateSolidBrush(fill);
            let pen = CreatePen(PS_SOLID, 1, outline);
            let old_brush = SelectObject(item.hDC, brush);
            let old_pen = SelectObject(item.hDC, pen);
            let r = item.rcItem;
            let _ = RoundRect(item.hDC, r.left, r.top, r.right, r.bottom, 12, 12);
            let _ = SelectObject(item.hDC, old_brush);
            let _ = SelectObject(item.hDC, old_pen);
            let _ = DeleteObject(HGDIOBJ(brush.0 as *mut _));
            let _ = DeleteObject(HGDIOBJ(pen.0 as *mut _));
            let mut label = if item.CtlID == 1 {
                "Сохранить настройки"
            } else {
                "Отмена"
            }
            .encode_utf16()
            .chain([0])
            .collect::<Vec<_>>();
            let mut bounds = RECT {
                left: r.left + 8,
                top: r.top,
                right: r.right - 8,
                bottom: r.bottom,
            };
            let _ = SetTextColor(item.hDC, text);
            let _ = SetBkMode(item.hDC, TRANSPARENT);
            let _ = DrawTextW(
                item.hDC,
                &mut label,
                &mut bounds,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            return LRESULT(1);
        }
        WM_COMMAND if w.0 == 1 => save(h),
        WM_COMMAND if w.0 == 2 => {
            let _ = DestroyWindow(h);
        }
        WM_DESTROY => {
            let body = BODY_FONT.replace(0);
            let title = TITLE_FONT.replace(0);
            if body != 0 {
                let _ = DeleteObject(HGDIOBJ(body as *mut _));
            }
            if title != 0 {
                let _ = DeleteObject(HGDIOBJ(title as *mut _));
            }
        }
        _ => return DefWindowProcW(h, m, w, l),
    }
    LRESULT(0)
}
