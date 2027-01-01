#![windows_subsystem = "windows"]
mod settings;
mod work;
use std::cell::{Cell, RefCell};
use std::sync::Arc;
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        System::LibraryLoader::GetModuleHandleW,
        System::{DataExchange::*, Memory::*},
        UI::{HiDpi::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
    },
};

const DONE: u32 = WM_APP + 1;
const TRAY: u32 = WM_APP + 2;
const SHOW: u32 = WM_APP + 3;
const PREVIEW: u32 = WM_APP + 4;
const TRANSLATED: u32 = WM_APP + 5;
const TRAY_GUID: GUID = GUID::from_u128(0x2fb6f3ee_4b1f_4d1a_9dc7_1b6f2e8a6117);
const CMD_SELECT: usize = 1;
const CMD_EXIT: usize = 2;
const CMD_SETTINGS: usize = 3;
const CMD_PREVIEW: usize = 4;
const CMD_PIN: usize = 5;
const CMD_TRANSLATE: usize = 6;
const CMD_COPY: usize = 7;
const EM_GETSEL: u32 = 0x00b0;
const CF_UNICODETEXT_FORMAT: u32 = 13;
const INLINE_HEADER_HEIGHT: i32 = 32;
const TRANSLATION_BLUR_RADIUS: usize = 96;
const COLOR_NAVY: COLORREF = COLORREF(0x00312820);
const COLOR_ACCENT: COLORREF = COLORREF(0x00d4872e);
const COLOR_CANVAS: COLORREF = COLORREF(0x0027221f);
const COLOR_PANEL: COLORREF = COLORREF(0x00332e2a);
const COLOR_TEXT: COLORREF = COLORREF(0x00f4f1ee);
const COLOR_MUTED: COLORREF = COLORREF(0x00b4aa9f);
const COLOR_BORDER: COLORREF = COLORREF(0x004a423b);

struct CaptureResult {
    text: String,
    source_text: Option<String>,
    pixels: Vec<u8>,
    blurred_pixels: Vec<u8>,
    width: i32,
    height: i32,
    region: RECT,
    generation: u64,
}

struct TranslationResult {
    translation: std::result::Result<String, String>,
    region: RECT,
    generation: u64,
}

fn can_auto_translate(source_text: Option<&str>) -> bool {
    matches!(source_text, Some(text) if !text.trim().is_empty())
}

#[derive(Clone)]
struct PreviewFrame {
    pixels: Arc<[u8]>,
    blurred_pixels: Arc<[u8]>,
    width: i32,
    height: i32,
}

fn blur_capture(pixels: &[u8], width: i32, height: i32, radius: usize) -> Vec<u8> {
    let Some(expected_len) = width
        .checked_mul(height)
        .and_then(|count| count.checked_mul(4))
        .filter(|_| width > 0 && height > 0)
        .map(|count| count as usize)
    else {
        return pixels.to_vec();
    };
    if pixels.len() != expected_len || radius == 0 {
        return pixels.to_vec();
    }

    let width = width as usize;
    let height = height as usize;
    let diameter = (radius * 2 + 1) as u64;
    let mut horizontal = vec![0; pixels.len()];
    let mut blurred = vec![0; pixels.len()];

    for y in 0..height {
        let row = y * width * 4;
        let mut sums = [0u64; 4];
        for offset in 0..=(radius * 2) {
            let x = (offset as isize - radius as isize).clamp(0, width as isize - 1) as usize;
            for channel in 0..4 {
                sums[channel] += pixels[row + x * 4 + channel] as u64;
            }
        }
        for x in 0..width {
            for channel in 0..4 {
                horizontal[row + x * 4 + channel] = (sums[channel] / diameter) as u8;
            }
            let leaving = (x as isize - radius as isize).clamp(0, width as isize - 1) as usize;
            let entering = (x as isize + radius as isize + 1).clamp(0, width as isize - 1) as usize;
            for channel in 0..4 {
                sums[channel] -= pixels[row + leaving * 4 + channel] as u64;
                sums[channel] += pixels[row + entering * 4 + channel] as u64;
            }
        }
    }

    for x in 0..width {
        let mut sums = [0u64; 4];
        for offset in 0..=(radius * 2) {
            let y = (offset as isize - radius as isize).clamp(0, height as isize - 1) as usize;
            for channel in 0..4 {
                sums[channel] += horizontal[(y * width + x) * 4 + channel] as u64;
            }
        }
        for y in 0..height {
            for channel in 0..4 {
                blurred[(y * width + x) * 4 + channel] = (sums[channel] / diameter) as u8;
            }
            let leaving = (y as isize - radius as isize).clamp(0, height as isize - 1) as usize;
            let entering =
                (y as isize + radius as isize + 1).clamp(0, height as isize - 1) as usize;
            for channel in 0..4 {
                sums[channel] -= horizontal[(leaving * width + x) * 4 + channel] as u64;
                sums[channel] += horizontal[(entering * width + x) * 4 + channel] as u64;
            }
        }
    }
    blurred
}

fn image_display_rect(
    image_width: i32,
    image_height: i32,
    window_width: i32,
    window_height: i32,
) -> (i32, i32, i32, i32) {
    let available_width = window_width.max(1);
    let available_height = (window_height - INLINE_HEADER_HEIGHT).max(1);
    let scale = (available_width as f32 / image_width.max(1) as f32)
        .max(available_height as f32 / image_height.max(1) as f32);
    let width = (image_width.max(1) as f32 * scale).round() as i32;
    let height = (image_height.max(1) as f32 * scale).round() as i32;
    let left = (available_width - width) / 2;
    let top = INLINE_HEADER_HEIGHT + (available_height - height) / 2;
    (left, top, left + width, top + height)
}

fn inline_toolbar_hit(client_width: i32, point: POINT) -> usize {
    if !(5..32).contains(&point.y) {
        return 0;
    }
    if (client_width - 94..client_width - 50).contains(&point.x) {
        CMD_PIN
    } else if (client_width - 142..client_width - 98).contains(&point.x) {
        CMD_COPY
    } else if (client_width - 46..client_width - 4).contains(&point.x) {
        CMD_EXIT
    } else {
        0
    }
}

fn inline_toolbar_rect(client_width: i32) -> RECT {
    RECT {
        left: client_width - 200,
        top: 0,
        right: client_width,
        bottom: INLINE_HEADER_HEIGHT,
    }
}

fn inline_drag_hit(window: RECT, cursor: POINT) -> bool {
    cursor.y >= window.top
        && cursor.y < window.top + INLINE_HEADER_HEIGHT
        && cursor.x >= window.left
        && cursor.x < window.right - 142
}

fn inline_resize_hit(window: RECT, cursor: POINT, border: i32) -> Option<i32> {
    let left = cursor.x < window.left + border;
    let right = cursor.x >= window.right - border;
    let top = cursor.y < window.top + border;
    let bottom = cursor.y >= window.bottom - border;
    match (left, right, top, bottom) {
        (true, _, true, _) => Some(HTTOPLEFT as i32),
        (_, true, true, _) => Some(HTTOPRIGHT as i32),
        (true, _, _, true) => Some(HTBOTTOMLEFT as i32),
        (_, true, _, true) => Some(HTBOTTOMRIGHT as i32),
        (true, _, _, _) => Some(HTLEFT as i32),
        (_, true, _, _) => Some(HTRIGHT as i32),
        (_, _, true, _) => Some(HTTOP as i32),
        (_, _, _, true) => Some(HTBOTTOM as i32),
        _ => None,
    }
}

fn translation_text_rect(image_rect: RECT) -> RECT {
    RECT {
        left: image_rect.left + 12,
        top: image_rect.top + 10,
        right: image_rect.right - 12,
        bottom: image_rect.bottom - 10,
    }
}

fn translation_edit_rect(client: RECT) -> RECT {
    translation_text_rect(RECT {
        left: 0,
        top: INLINE_HEADER_HEIGHT,
        right: client.right,
        bottom: client.bottom,
    })
}

thread_local! {
    static MAIN: Cell<isize> = Cell::new(0); static RESULT: Cell<isize> = Cell::new(0);
    static OVER: Cell<isize> = Cell::new(0); static DRAG: Cell<Option<(POINT, POINT)>> = Cell::new(None);
    static TASKBAR: Cell<u32> = Cell::new(0); static TRAY_DATA: Cell<Option<NOTIFYICONDATAW>> = Cell::new(None);
    static TRAY_ADDED: Cell<bool> = Cell::new(false);
    static INLINE: Cell<isize> = Cell::new(0); static INLINE_TEXT: RefCell<String> = RefCell::new(String::new());
    static INLINE_FRAME: RefCell<Option<PreviewFrame>> = RefCell::new(None);
    static INLINE_PINNED: Cell<bool> = Cell::new(false);
    static INLINE_HOVER: Cell<usize> = Cell::new(0);
    static INLINE_HINT: RefCell<String> = RefCell::new(String::new());
    static INLINE_FONT_STEP: Cell<i32> = const { Cell::new(0) };
    static INLINE_FONT_SIZE: Cell<i32> = const { Cell::new(0) };
    static INLINE_EDIT_MOUSE_DOWN_SELECTION: Cell<Option<((u32, u32), POINT)>> = const { Cell::new(None) };
    static INLINE_FONT: Cell<isize> = const { Cell::new(0) };
    static INLINE_EDIT_ORIGINAL_PROC: Cell<isize> = const { Cell::new(0) };
    static INLINE_EDIT: Cell<isize> = const { Cell::new(0) };
    static PREVIEW_WIN: Cell<isize> = Cell::new(0); static PREVIEW_FRAME: RefCell<Option<PreviewFrame>> = RefCell::new(None);
    static RESULT_PINNED: Cell<bool> = Cell::new(false); static PREVIEW_PINNED: Cell<bool> = Cell::new(false);
    static SOURCE_TEXT: RefCell<Option<String>> = RefCell::new(None); static SOURCE_REGION: Cell<RECT> = Cell::new(RECT { left: 0, top: 0, right: 0, bottom: 0 });
    static CAPTURE_GENERATION: Cell<u64> = Cell::new(0);
    static EDIT_BRUSH: Cell<isize> = Cell::new(0);
}
fn hw(v: isize) -> HWND {
    HWND(v as *mut _)
}
fn wide(s: &str) -> Vec<u16> {
    s.replace('\n', "\r\n").encode_utf16().chain([0]).collect()
}

unsafe fn tray_restore(n: &NOTIFYICONDATAW) -> bool {
    if TRAY_ADDED.get() {
        if Shell_NotifyIconW(NIM_MODIFY, n).as_bool() {
            return true;
        }
    }
    let added = Shell_NotifyIconW(NIM_ADD, n).as_bool();
    TRAY_ADDED.set(added);
    added
}

unsafe fn set_pinned(h: HWND, pinned: bool) {
    let after = if pinned { HWND_TOPMOST } else { HWND_NOTOPMOST };
    let _ = SetWindowPos(
        h,
        after,
        0,
        0,
        0,
        0,
        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
    );
}

unsafe fn dark_titlebar(h: HWND) {
    let enabled = BOOL(1);
    let _ = DwmSetWindowAttribute(
        h,
        DWMWA_USE_IMMERSIVE_DARK_MODE,
        &enabled as *const _ as *const std::ffi::c_void,
        std::mem::size_of_val(&enabled) as u32,
    );
}

unsafe fn toggle_result_pin() {
    if !IsWindow(hw(RESULT.get())).as_bool() {
        return;
    }
    let pinned = !RESULT_PINNED.get();
    RESULT_PINNED.set(pinned);
    set_pinned(hw(RESULT.get()), pinned);
    let label = wide(if pinned {
        "Снять закрепление"
    } else {
        "Закрепить поверх окон"
    });
    if let Ok(button) = GetDlgItem(hw(RESULT.get()), CMD_PIN as i32) {
        let _ = SetWindowTextW(button, PCWSTR(label.as_ptr()));
    }
}

unsafe fn window(class: PCWSTR, ex: WINDOW_EX_STYLE, style: WINDOW_STYLE, r: [i32; 4]) -> HWND {
    let inst = GetModuleHandleW(None).unwrap();
    CreateWindowExW(
        ex,
        class,
        w!("SnapTr 1.0.0 — перевод"),
        style,
        r[0],
        r[1],
        r[2],
        r[3],
        None,
        None,
        inst,
        None,
    )
    .unwrap()
}

unsafe fn draw_label(
    dc: HDC,
    text: &str,
    rect: RECT,
    height: i32,
    weight: i32,
    color: COLORREF,
    flags: DRAW_TEXT_FORMAT,
) {
    let font = CreateFontW(
        height,
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        1,
        0,
        0,
        5,
        0,
        w!("Segoe UI"),
    );
    let old = SelectObject(dc, font);
    let _ = SetTextColor(dc, color);
    let _ = SetBkMode(dc, TRANSPARENT);
    let mut value = wide(text);
    let mut bounds = rect;
    let _ = DrawTextW(dc, &mut value, &mut bounds, flags | DT_NOPREFIX);
    let _ = SelectObject(dc, old);
    let _ = DeleteObject(HGDIOBJ(font.0 as *mut _));
}

unsafe fn text_fits(dc: HDC, text: &[u16], area: RECT, size: i32) -> bool {
    let font = CreateFontW(-size, 0, 0, 0, 500, 0, 0, 0, 1, 0, 5, 0, 0, w!("Segoe UI"));
    let old = SelectObject(dc, font);
    let mut text = text.to_vec();
    let mut measured = RECT {
        left: area.left,
        top: area.top,
        right: area.right,
        bottom: area.top,
    };
    let _ = DrawTextW(
        dc,
        &mut text,
        &mut measured,
        DT_LEFT | DT_TOP | DT_WORDBREAK | DT_CALCRECT | DT_NOPREFIX,
    );
    let _ = SelectObject(dc, old);
    let _ = DeleteObject(HGDIOBJ(font.0 as *mut _));
    measured.bottom <= area.bottom && measured.right <= area.right
}

unsafe fn fit_text_font(dc: HDC, text: &str, area: RECT, maximum: i32) -> i32 {
    let text = wide(text);
    let mut low = 1;
    let mut high = maximum.max(1);
    let mut best = 1;
    while low <= high {
        let size = low + (high - low) / 2;
        if text_fits(dc, &text, area, size) {
            best = size;
            low = size + 1;
        } else {
            high = size - 1;
        }
    }
    best
}

fn selected_text_from_utf16(text: &[u16], start: usize, end: usize) -> Option<String> {
    let (start, end) = normalized_selection(start, end, text.len())?;
    Some(String::from_utf16_lossy(&text[start..end]).replace("\r\n", "\n"))
}

fn translation_text_from_utf16(text: &[u16]) -> String {
    String::from_utf16_lossy(text).replace("\r\n", "\n")
}

fn normalized_selection(start: usize, end: usize, text_len: usize) -> Option<(usize, usize)> {
    let (start, end) = (start.min(end), start.max(end));
    (start < end && end <= text_len).then_some((start, end))
}

fn selection_changed(before: (u32, u32), after: (u32, u32)) -> bool {
    let range =
        |(start, end): (u32, u32)| (start != end).then_some((start.min(end), start.max(end)));
    range(after).is_some() && range(after) != range(before)
}

fn should_auto_copy_selection(
    before: Option<(u32, u32)>,
    after: (u32, u32),
    dragged: bool,
) -> bool {
    after.0 != after.1 && (dragged || before.is_some_and(|before| selection_changed(before, after)))
}

unsafe fn translation_selection(edit: HWND) -> (u32, u32) {
    let mut start = 0u32;
    let mut end = 0u32;
    let _ = SendMessageW(
        edit,
        EM_GETSEL,
        WPARAM((&mut start as *mut u32) as usize),
        LPARAM((&mut end as *mut u32) as isize),
    );
    (start, end)
}

unsafe fn selected_translation_text(edit: HWND) -> String {
    let (start, end) = translation_selection(edit);
    let length = GetWindowTextLengthW(edit).max(0) as usize;
    let mut buffer = vec![0u16; length + 1];
    let copied = GetWindowTextW(edit, &mut buffer).max(0) as usize;
    selected_text_from_utf16(&buffer[..copied], start as usize, end as usize)
        .unwrap_or_else(|| INLINE_TEXT.with(|value| value.borrow().clone()))
}

unsafe fn repaint_translation_area(parent: HWND, edit: HWND) -> bool {
    let mut bounds = RECT::default();
    if GetWindowRect(edit, &mut bounds).is_err() {
        return false;
    }
    let mut top_left = POINT {
        x: bounds.left,
        y: bounds.top,
    };
    let mut bottom_right = POINT {
        x: bounds.right,
        y: bounds.bottom,
    };
    if !ScreenToClient(parent, &mut top_left).as_bool()
        || !ScreenToClient(parent, &mut bottom_right).as_bool()
    {
        return false;
    }
    let area = RECT {
        left: top_left.x,
        top: top_left.y,
        right: bottom_right.x,
        bottom: bottom_right.y,
    };
    RedrawWindow(
        parent,
        Some(&area),
        None,
        RDW_INVALIDATE | RDW_ALLCHILDREN | RDW_UPDATENOW,
    )
    .as_bool()
}

unsafe fn copy_inline_selection(owner: HWND) {
    let edit = hw(INLINE_EDIT.get());
    let text = selected_translation_text(edit);
    copy_inline_text(owner, &text);
}

unsafe fn copy_inline_translation(owner: HWND) {
    let edit = hw(INLINE_EDIT.get());
    let length = GetWindowTextLengthW(edit).max(0) as usize;
    let mut buffer = vec![0u16; length + 1];
    let copied = GetWindowTextW(edit, &mut buffer).max(0) as usize;
    let text = if copied == 0 {
        INLINE_TEXT.with(|value| value.borrow().clone())
    } else {
        translation_text_from_utf16(&buffer[..copied])
    };
    copy_inline_text(owner, &text);
}

unsafe fn copy_inline_text(owner: HWND, text: &str) {
    let hint = match copy_to_clipboard(owner, text) {
        Ok(()) => "Скопировано",
        Err(_) => "Не удалось скопировать",
    };
    INLINE_HINT.with(|value| *value.borrow_mut() = hint.into());
    let mut client = RECT::default();
    let _ = GetClientRect(owner, &mut client);
    let _ = InvalidateRect(owner, Some(&inline_toolbar_rect(client.right)), false);
}

unsafe extern "system" fn translation_edit_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if m == WM_LBUTTONDOWN || m == WM_LBUTTONDBLCLK {
        INLINE_EDIT_MOUSE_DOWN_SELECTION.set(Some((translation_selection(h), point(l))));
    }
    let original = INLINE_EDIT_ORIGINAL_PROC.get();
    let result = if original != 0 {
        CallWindowProcW(std::mem::transmute(original), h, m, w, l)
    } else {
        DefWindowProcW(h, m, w, l)
    };
    if m == WM_LBUTTONUP {
        let before = INLINE_EDIT_MOUSE_DOWN_SELECTION.take();
        let after = translation_selection(h);
        if let Ok(parent) = GetParent(h) {
            let dragged = before.is_some_and(|(_, start)| start != point(l));
            let previous = before.map(|(selection, _)| selection);
            if should_auto_copy_selection(previous, after, dragged) {
                copy_inline_selection(parent);
            }
            if after.0 != after.1 {
                if SetFocus(parent).is_err() {
                    log("failed to hide translation selection highlight");
                } else if !repaint_translation_area(parent, h) {
                    log("failed to repaint translation selection area");
                }
            }
        }
    }
    if m == WM_NCDESTROY {
        INLINE_EDIT_MOUSE_DOWN_SELECTION.set(None);
        INLINE_EDIT_ORIGINAL_PROC.set(0);
    }
    result
}

unsafe fn copy_to_clipboard(owner: HWND, text: &str) -> std::result::Result<(), String> {
    let mut value = wide(text);
    let bytes = value.len() * std::mem::size_of::<u16>();
    let memory = GlobalAlloc(GMEM_MOVEABLE, bytes).map_err(|e| e.to_string())?;
    let pointer = GlobalLock(memory);
    if pointer.is_null() {
        let _ = GlobalFree(memory);
        return Err("Не удалось выделить память для буфера обмена.".into());
    }
    std::ptr::copy_nonoverlapping(value.as_mut_ptr(), pointer as *mut u16, value.len());
    let _ = GlobalUnlock(memory);
    if let Err(error) = OpenClipboard(owner) {
        let _ = GlobalFree(memory);
        return Err(format!("Не удалось открыть буфер обмена: {error}"));
    }
    let result = EmptyClipboard()
        .and_then(|()| SetClipboardData(CF_UNICODETEXT_FORMAT, HANDLE(memory.0)).map(|_| ()))
        .map_err(|e| e.to_string());
    if result.is_err() {
        let _ = GlobalFree(memory);
    }
    let close_result = CloseClipboard().map_err(|e| e.to_string());
    result.and(close_result)
}

unsafe fn pin_inline_window(h: HWND, pinned: bool) {
    INLINE_PINNED.set(pinned);
    let insert_after = if pinned { HWND_TOPMOST } else { HWND_NOTOPMOST };
    let _ = SetWindowPos(
        h,
        insert_after,
        0,
        0,
        0,
        0,
        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
    );
}

unsafe fn resize_translation_edit(h: HWND, client: RECT) {
    if INLINE_FRAME.with(|value| value.borrow().is_none()) {
        return;
    }
    let edit_rect = translation_edit_rect(client);
    let edit = hw(INLINE_EDIT.get());
    if !IsWindow(edit).as_bool() {
        return;
    }
    let width = (edit_rect.right - edit_rect.left).max(1);
    let height = (edit_rect.bottom - edit_rect.top).max(1);
    let _ = MoveWindow(edit, edit_rect.left, edit_rect.top, width, height, false);
    let text = INLINE_TEXT.with(|value| value.borrow().clone());
    let base_maximum = (client
        .right
        .min(client.bottom - INLINE_HEADER_HEIGHT)
        .max(1)
        / 10)
        .clamp(16, 60);
    let maximum = (base_maximum + INLINE_FONT_STEP.get()).clamp(6, 100);
    let dc = GetDC(h);
    let font_size = fit_text_font(dc, &text, edit_rect, maximum);
    ReleaseDC(h, dc);
    if INLINE_FONT_SIZE.get() != font_size {
        let font = CreateFontW(
            -font_size,
            0,
            0,
            0,
            500,
            0,
            0,
            0,
            1,
            0,
            5,
            0,
            0,
            w!("Segoe UI"),
        );
        let _ = SendMessageW(edit, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(0));
        let previous = INLINE_FONT.replace(font.0 as isize);
        INLINE_FONT_SIZE.set(font_size);
        if previous != 0 {
            let _ = DeleteObject(HGDIOBJ(previous as *mut _));
        }
        let _ = InvalidateRect(edit, None, false);
    }
    let _ = RedrawWindow(h, None, None, RDW_INVALIDATE | RDW_ALLCHILDREN);
}

unsafe fn commands() -> HMENU {
    let menu = CreatePopupMenu().unwrap();
    for (id, name) in [
        (CMD_SELECT, w!("Выделить область")),
        (CMD_PREVIEW, w!("Открыть снимок")),
        (CMD_SETTINGS, w!("Настройки")),
        (CMD_EXIT, w!("Выход")),
    ] {
        let _ = AppendMenuW(menu, MF_STRING, id, name);
    }
    menu
}

unsafe fn inline_translation(text: &str, region: RECT, frame: PreviewFrame) {
    if text.is_empty() {
        return;
    }
    INLINE_TEXT.with(|value| *value.borrow_mut() = text.to_string());
    INLINE_FRAME.with(|value| *value.borrow_mut() = Some(frame));
    let screen_left = GetSystemMetrics(SM_XVIRTUALSCREEN);
    let screen_top = GetSystemMetrics(SM_YVIRTUALSCREEN);
    let screen_width = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1);
    let screen_height = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1);
    let width = (region.right - region.left)
        .max(320)
        .min((screen_width as f32 * 0.94) as i32)
        .max(1);
    let height = (region.bottom - region.top)
        .max(240)
        .min((screen_height as f32 * 0.92) as i32)
        .max(1);
    let left = region
        .left
        .clamp(screen_left, screen_left + screen_width - width);
    let top = region
        .top
        .clamp(screen_top, screen_top + screen_height - height);
    let h = CreateWindowExW(
        WS_EX_TOOLWINDOW,
        w!("SnapInline"),
        w!("SnapTr — перевод"),
        WS_POPUP | WS_THICKFRAME,
        left,
        top,
        width,
        height,
        None,
        None,
        GetModuleHandleW(None).unwrap(),
        None,
    )
    .unwrap();
    INLINE.set(h.0 as isize);
    INLINE_PINNED.set(false);
    INLINE_HOVER.set(0);
    INLINE_HINT.with(|value| value.borrow_mut().clear());
    INLINE_FONT_STEP.set(0);
    INLINE_FONT_SIZE.set(0);
    let title = wide("SnapTr — перевод (перетащите заголовок)");
    let _ = SetWindowTextW(h, PCWSTR(title.as_ptr()));
    let edit = CreateWindowExW(
        WS_EX_TRANSPARENT,
        w!("EDIT"),
        w!(""),
        WS_CHILD | WS_VISIBLE | WINDOW_STYLE((ES_MULTILINE | ES_READONLY) as u32),
        0,
        0,
        1,
        1,
        h,
        HMENU(1 as *mut _),
        GetModuleHandleW(None).unwrap(),
        None,
    )
    .unwrap();
    let original_proc = SetWindowLongPtrW(
        edit,
        GWLP_WNDPROC,
        translation_edit_proc as *const () as usize as isize,
    );
    if original_proc == 0 {
        log("failed to install translation edit focus handler");
    } else {
        INLINE_EDIT_ORIGINAL_PROC.set(original_proc);
    }
    let content = wide(text);
    let _ = SetWindowTextW(edit, PCWSTR(content.as_ptr()));
    INLINE_EDIT.set(edit.0 as isize);
    let _ = SetFocus(edit);
    let _ = ShowWindow(h, SW_SHOWNORMAL);
    let _ = UpdateWindow(h);
    let mut client = RECT::default();
    let _ = GetClientRect(h, &mut client);
    resize_translation_edit(h, client);
}

unsafe fn open_preview() {
    let frame_exists = PREVIEW_FRAME.with(|frame| frame.borrow().is_some());
    if !frame_exists {
        return;
    }
    if IsWindow(hw(PREVIEW_WIN.get())).as_bool() {
        let _ = ShowWindow(hw(PREVIEW_WIN.get()), SW_SHOWNORMAL);
        let _ = SetForegroundWindow(hw(PREVIEW_WIN.get()));
        return;
    }
    let (width, height) = PREVIEW_FRAME.with(|frame| {
        let f = frame.borrow();
        let f = f.as_ref().unwrap();
        let scale = (900.0 / f.width.max(f.height) as f32).min(1.0);
        (
            (f.width as f32 * scale) as i32,
            (f.height as f32 * scale) as i32,
        )
    });
    let w = (width + 32).max(420);
    let h = (height + 88).max(320);
    let preview = window(
        w!("SnapPreview"),
        WS_EX_APPWINDOW,
        WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
        [160, 160, w, h],
    );
    PREVIEW_WIN.set(preview.0 as isize);
    dark_titlebar(preview);
    let title = wide("SnapTr — выделенная область");
    let _ = SetWindowTextW(preview, PCWSTR(title.as_ptr()));
    CreateWindowExW(
        Default::default(),
        w!("BUTTON"),
        w!("Закрепить поверх окон"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
        0,
        0,
        1,
        1,
        preview,
        HMENU(CMD_PIN as *mut _),
        None,
        None,
    )
    .unwrap();
    let _ = ShowWindow(preview, SW_SHOWNORMAL);
    let _ = SetForegroundWindow(preview);
}

unsafe fn overlay() {
    if IsWindow(hw(OVER.get())).as_bool() {
        return;
    }
    if IsWindow(hw(INLINE.get())).as_bool() {
        let _ = DestroyWindow(hw(INLINE.get()));
    }
    let r = [
        SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN,
        SM_CXVIRTUALSCREEN,
        SM_CYVIRTUALSCREEN,
    ]
    .map(|m| GetSystemMetrics(m));
    let h = window(
        w!("SnapOverlay"),
        WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        WS_POPUP,
        r,
    );
    OVER.set(h.0 as isize);
    DRAG.set(None);
    let _ = SetLayeredWindowAttributes(h, COLORREF(0), 100, LWA_ALPHA);
    let _ = ShowWindow(h, SW_SHOW);
    let _ = SetForegroundWindow(h);
}

/// Снимок области в память (на диск ничего не пишется).
unsafe fn grab(r: RECT) -> Option<(Vec<u8>, i32, i32)> {
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    if w < 5 || h < 5 {
        return None;
    }
    let k = if w.max(h) <= 1300 { 2 } else { 1 };
    let max = windows::Media::Ocr::OcrEngine::MaxImageDimension().unwrap_or(2600) as f32;
    let f = (k as f32).min(max / w.max(h) as f32);
    let (sw, sh) = ((w as f32 * f) as i32, (h as f32 * f) as i32);
    let (dw, dh) = (sw.max(50), sh.max(50));
    let screen = GetDC(None);
    let dc = CreateCompatibleDC(screen);
    let bi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: 40,
            biWidth: dw,
            biHeight: -dh,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
    let old = SelectObject(dc, bmp);
    SetStretchBltMode(dc, HALFTONE);
    let ok = StretchBlt(dc, 0, 0, sw, sh, screen, r.left, r.top, w, h, SRCCOPY).as_bool();
    let _ = GdiFlush();
    let px = std::slice::from_raw_parts(bits as *const u8, (dw * dh * 4) as usize).to_vec();
    SelectObject(dc, old);
    let _ = DeleteObject(bmp);
    let _ = DeleteDC(dc);
    ReleaseDC(None, screen);
    ok.then_some((px, dw, dh))
}

unsafe fn run(r: RECT) {
    std::thread::sleep(std::time::Duration::from_millis(150)); // ждём исчезновения затемнения
    let Some((px, w, h)) = grab(r) else { return };
    let generation = CAPTURE_GENERATION.get() + 1;
    CAPTURE_GENERATION.set(generation);
    SOURCE_TEXT.with(|text| *text.borrow_mut() = None);
    if let Ok(button) = GetDlgItem(hw(RESULT.get()), CMD_TRANSLATE as i32) {
        let _ = EnableWindow(button, false);
    }
    if let Ok(button) = GetDlgItem(hw(RESULT.get()), CMD_PREVIEW as i32) {
        let _ = EnableWindow(button, false);
    }
    let (main, ocr_mode) = (MAIN.get(), settings::load().ocr);
    std::thread::spawn(move || {
        let (text, source_text) = match work::ocr(&px, w, h, &ocr_mode) {
            Err(e) => (format!("Ошибка распознавания: {e}"), None),
            Ok(result) if result.text.is_empty() => (
                "Текст не найден. Выделите область крупнее и проверьте, что в Windows установлен OCR нужного языка.".into(),
                None,
            ),
            Ok(result) => (result.text.clone(), Some(result.text)),
        };
        let blurred_pixels = blur_capture(&px, w, h, TRANSLATION_BLUR_RADIUS);
        let capture = CaptureResult {
            text,
            source_text,
            pixels: px,
            blurred_pixels,
            width: w,
            height: h,
            region: r,
            generation,
        };
        let p = Box::into_raw(Box::new(capture));
        if PostMessageW(hw(main), DONE, WPARAM(0), LPARAM(p as isize)).is_err() {
            drop(Box::from_raw(p));
        }
    });
}

unsafe fn translate_selected() {
    let source = SOURCE_TEXT.with(|text| text.borrow().clone());
    let Some(source) = source else {
        INLINE_HINT.with(|value| *value.borrow_mut() = "Сначала выделите область с текстом".into());
        if IsWindow(hw(INLINE.get())).as_bool() {
            let _ = InvalidateRect(hw(INLINE.get()), None, true);
        }
        return;
    };
    let generation = CAPTURE_GENERATION.get();
    let region = SOURCE_REGION.get();
    let target = settings::load().target_code();
    let main = MAIN.get();
    if let Ok(button) = GetDlgItem(hw(RESULT.get()), CMD_TRANSLATE as i32) {
        let _ = EnableWindow(button, false);
    }
    std::thread::spawn(move || {
        let translation = work::translate(&source, &target)
            .map_err(|error| error.to_string())
            .and_then(|text| {
                if text.trim().is_empty() {
                    Err("Перевод не вернул текст.".to_string())
                } else {
                    Ok(text)
                }
            });
        let result = TranslationResult {
            translation,
            region,
            generation,
        };
        let p = Box::into_raw(Box::new(result));
        if PostMessageW(hw(main), TRANSLATED, WPARAM(0), LPARAM(p as isize)).is_err() {
            drop(Box::from_raw(p));
        }
    });
}

fn point(l: LPARAM) -> POINT {
    POINT {
        x: l.0 as i16 as i32,
        y: (l.0 >> 16) as i16 as i32,
    }
}
fn rect(a: POINT, b: POINT) -> RECT {
    RECT {
        left: a.x.min(b.x),
        top: a.y.min(b.y),
        right: a.x.max(b.x),
        bottom: a.y.max(b.y),
    }
}

unsafe extern "system" fn over_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_SETCURSOR => {
            SetCursor(LoadCursorW(None, IDC_CROSS).unwrap());
            return LRESULT(1);
        }
        WM_LBUTTONDOWN => {
            SetCapture(h);
            DRAG.set(Some((point(l), point(l))));
        }
        WM_MOUSEMOVE => {
            if let Some((a, _)) = DRAG.get() {
                DRAG.set(Some((a, point(l))));
                let _ = InvalidateRect(h, None, false);
            }
        }
        WM_LBUTTONUP => {
            if let Some((a, _)) = DRAG.take() {
                let mut r = rect(a, point(l));
                let mut o = POINT::default();
                let _ = ClientToScreen(h, &mut o);
                r.left += o.x;
                r.right += o.x;
                r.top += o.y;
                r.bottom += o.y;
                let _ = ReleaseCapture();
                let _ = DestroyWindow(h);
                if r.right - r.left < 5 || r.bottom - r.top < 5 {
                    // одиночный клик: берём окно под курсором
                    let top = GetAncestor(
                        WindowFromPoint(POINT {
                            x: r.left,
                            y: r.top,
                        }),
                        GA_ROOT,
                    );
                    let _ = GetWindowRect(top, &mut r);
                }
                run(r);
            }
        }
        WM_KEYDOWN if w.0 == 'C' as usize && GetKeyState(VK_CONTROL.0 as i32) < 0 => {
            let edit = hw(INLINE_EDIT.get());
            let (start, end) = translation_selection(edit);
            if start != end {
                copy_inline_selection(h);
            }
        }
        WM_KEYDOWN if w.0 == VK_ESCAPE.0 as usize => {
            let _ = DestroyWindow(h);
        }
        WM_KEYDOWN if w.0 == VK_RETURN.0 as usize => {
            let mut r = RECT::default();
            let _ = GetWindowRect(h, &mut r);
            let _ = DestroyWindow(h);
            run(r);
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(h, &mut ps);
            FillRect(dc, &ps.rcPaint, HBRUSH(GetStockObject(BLACK_BRUSH).0));
            if let Some((a, b)) = DRAG.get() {
                FillRect(dc, &rect(a, b), HBRUSH(GetStockObject(WHITE_BRUSH).0));
            }
            let _ = EndPaint(h, &ps);
        }
        _ => return DefWindowProcW(h, m, w, l),
    }
    LRESULT(0)
}

unsafe extern "system" fn result_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if m == WM_SIZE {
        let p = point(l);
        let gap = 16;
        let button_w = ((p.x - gap * 6).max(5) / 5).max(1);
        for (index, id) in [
            CMD_SELECT,
            CMD_TRANSLATE,
            CMD_PREVIEW,
            CMD_PIN,
            CMD_SETTINGS,
        ]
        .iter()
        .enumerate()
        {
            if let Ok(b) = GetDlgItem(h, *id as i32) {
                let _ = MoveWindow(
                    b,
                    gap + index as i32 * (button_w + gap),
                    92,
                    button_w,
                    42,
                    true,
                );
            }
        }
        if let Ok(e) = GetDlgItem(h, 1) {
            let _ = MoveWindow(
                e,
                gap + 6,
                210,
                (p.x - gap * 2 - 12).max(0),
                (p.y - 232).max(0),
                true,
            );
        }
    }
    if m == WM_GETMINMAXINFO {
        let info = &mut *(l.0 as *mut MINMAXINFO);
        info.ptMinTrackSize = POINT { x: 820, y: 560 };
        return LRESULT(0);
    }
    if m == WM_ERASEBKGND {
        return LRESULT(1);
    }
    if m == WM_PAINT {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(h, &mut ps);
        let mut client = RECT::default();
        let _ = GetClientRect(h, &mut client);
        let canvas = CreateSolidBrush(COLOR_CANVAS);
        FillRect(dc, &client, canvas);
        let _ = DeleteObject(HGDIOBJ(canvas.0 as *mut _));
        let header = RECT {
            left: 0,
            top: 0,
            right: client.right,
            bottom: 74,
        };
        let navy = CreateSolidBrush(COLOR_NAVY);
        FillRect(dc, &header, navy);
        let _ = DeleteObject(HGDIOBJ(navy.0 as *mut _));
        let accent = RECT {
            left: 0,
            top: 72,
            right: client.right,
            bottom: 74,
        };
        let blue = CreateSolidBrush(COLOR_ACCENT);
        FillRect(dc, &accent, blue);
        let _ = DeleteObject(HGDIOBJ(blue.0 as *mut _));
        draw_label(
            dc,
            "SnapTr",
            RECT {
                left: 24,
                top: 10,
                right: 220,
                bottom: 44,
            },
            -26,
            600,
            COLOR_TEXT,
            DT_LEFT,
        );
        draw_label(
            dc,
            "Перевод с экрана",
            RECT {
                left: 26,
                top: 44,
                right: 360,
                bottom: 68,
            },
            -14,
            400,
            COLOR_MUTED,
            DT_LEFT,
        );
        let card = RECT {
            left: 16,
            top: 154,
            right: client.right - 16,
            bottom: client.bottom - 16,
        };
        let panel = CreateSolidBrush(COLOR_PANEL);
        FillRect(dc, &card, panel);
        let border = CreateSolidBrush(COLOR_BORDER);
        FrameRect(dc, &card, border);
        draw_label(
            dc,
            "РАСПОЗНАННЫЙ ТЕКСТ",
            RECT {
                left: 30,
                top: 164,
                right: 400,
                bottom: 194,
            },
            -13,
            700,
            COLOR_MUTED,
            DT_LEFT,
        );
        let _ = DeleteObject(HGDIOBJ(panel.0 as *mut _));
        let _ = DeleteObject(HGDIOBJ(border.0 as *mut _));
        let _ = EndPaint(h, &ps);
        return LRESULT(0);
    }
    if m == WM_DRAWITEM && l.0 != 0 {
        let item = &mut *(l.0 as *mut windows::Win32::UI::Controls::DRAWITEMSTRUCT);
        let id = item.CtlID as usize;
        let (fill, text, outline) = match id {
            CMD_TRANSLATE => (COLOR_ACCENT, COLORREF(0x00ffffff), COLOR_ACCENT),
            CMD_SELECT => (COLOR_PANEL, COLOR_TEXT, COLOR_BORDER),
            CMD_PREVIEW => (COLOR_PANEL, COLOR_TEXT, COLOR_BORDER),
            CMD_PIN => (COLOR_PANEL, COLOR_TEXT, COLOR_BORDER),
            CMD_SETTINGS => (COLOR_PANEL, COLOR_TEXT, COLOR_BORDER),
            _ => return DefWindowProcW(h, m, w, l),
        };
        let disabled = item.itemState.0 & windows::Win32::UI::Controls::ODS_DISABLED.0 != 0;
        let selected = item.itemState.0 & windows::Win32::UI::Controls::ODS_SELECTED.0 != 0;
        let fill = if disabled {
            COLORREF(0x00413b35)
        } else if selected {
            COLORREF(0x009e6520)
        } else {
            fill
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
        let caption = match id {
            CMD_SELECT => "Выбрать область",
            CMD_TRANSLATE => "Перевести",
            CMD_PREVIEW => "Открыть снимок",
            CMD_PIN if RESULT_PINNED.get() => "Снять закрепление",
            CMD_PIN => "Закрепить поверх окон",
            CMD_SETTINGS => "Настройки",
            _ => "",
        };
        let disabled_text = if disabled { COLORREF(0x008f8981) } else { text };
        let _ = SetTextColor(item.hDC, disabled_text);
        let _ = SetBkMode(item.hDC, TRANSPARENT);
        draw_label(
            item.hDC,
            caption,
            RECT {
                left: r.left + 8,
                top: r.top,
                right: r.right - 8,
                bottom: r.bottom,
            },
            -15,
            600,
            disabled_text,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
        );
        if item.itemState.0 & windows::Win32::UI::Controls::ODS_FOCUS.0 != 0 {
            let _ = DrawFocusRect(
                item.hDC,
                &RECT {
                    left: r.left + 6,
                    top: r.top + 5,
                    right: r.right - 6,
                    bottom: r.bottom - 5,
                },
            );
        }
        return LRESULT(1);
    }
    if m == WM_CTLCOLOREDIT {
        let dc = HDC(w.0 as *mut _);
        let _ = SetTextColor(dc, COLOR_TEXT);
        let _ = SetBkColor(dc, COLOR_PANEL);
        let brush = if EDIT_BRUSH.get() == 0 {
            let brush = CreateSolidBrush(COLOR_PANEL);
            EDIT_BRUSH.set(brush.0 as isize);
            brush
        } else {
            HBRUSH(EDIT_BRUSH.get() as *mut _)
        };
        return LRESULT(brush.0 as isize);
    }
    if m == WM_COMMAND {
        match w.0 & 0xffff {
            CMD_SELECT => {
                let _ = PostMessageW(hw(MAIN.get()), WM_COMMAND, WPARAM(CMD_SELECT), LPARAM(0));
                return LRESULT(0);
            }
            CMD_PREVIEW => {
                open_preview();
                return LRESULT(0);
            }
            CMD_TRANSLATE => {
                let _ = PostMessageW(hw(MAIN.get()), WM_COMMAND, WPARAM(CMD_TRANSLATE), LPARAM(0));
                return LRESULT(0);
            }
            CMD_PIN => {
                toggle_result_pin();
                return LRESULT(0);
            }
            CMD_SETTINGS => {
                let _ = PostMessageW(hw(MAIN.get()), WM_COMMAND, WPARAM(CMD_SETTINGS), LPARAM(0));
                return LRESULT(0);
            }
            CMD_EXIT if l.0 == 0 => {
                let _ = PostMessageW(hw(MAIN.get()), WM_COMMAND, WPARAM(CMD_EXIT), LPARAM(0));
                return LRESULT(0);
            }
            _ => {}
        }
    }
    DefWindowProcW(h, m, w, l)
}

unsafe extern "system" fn inline_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_NCCALCSIZE => return LRESULT(0),
        WM_GETMINMAXINFO => {
            let info = &mut *(l.0 as *mut MINMAXINFO);
            info.ptMinTrackSize = POINT { x: 320, y: 240 };
            return LRESULT(0);
        }
        WM_SIZE => {
            let mut client = RECT::default();
            let _ = GetClientRect(h, &mut client);
            resize_translation_edit(h, client);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => {
            let dc = HDC(w.0 as *mut _);
            let _ = SetTextColor(dc, COLOR_TEXT);
            let _ = SetBkMode(dc, TRANSPARENT);
            return LRESULT(GetStockObject(NULL_BRUSH).0 as isize);
        }
        WM_KEYDOWN if w.0 == VK_ESCAPE.0 as usize => {
            let _ = DestroyWindow(h);
        }
        WM_NCHITTEST => {
            let cursor = point(l);
            let mut bounds = RECT::default();
            let _ = GetWindowRect(h, &mut bounds);
            if inline_toolbar_hit(
                bounds.right - bounds.left,
                POINT {
                    x: cursor.x - bounds.left,
                    y: cursor.y - bounds.top,
                },
            ) != 0
            {
                return LRESULT(HTCLIENT as isize);
            }
            if let Some(hit) = inline_resize_hit(bounds, cursor, 8) {
                return LRESULT(hit as isize);
            }
            if inline_drag_hit(bounds, cursor) {
                return LRESULT(HTCAPTION as isize);
            }
            return LRESULT(HTCLIENT as isize);
        }
        WM_MOUSEMOVE => {
            let p = point(l);
            let mut client = RECT::default();
            let _ = GetClientRect(h, &mut client);
            let hover = inline_toolbar_hit(client.right, p);
            if INLINE_HOVER.get() != hover {
                INLINE_HOVER.set(hover);
                INLINE_HINT.with(|value| value.borrow_mut().clear());
                let _ = InvalidateRect(h, Some(&inline_toolbar_rect(client.right)), false);
            }
            let mut tracking = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: h,
                dwHoverTime: 0,
            };
            let _ = TrackMouseEvent(&mut tracking);
        }
        windows::Win32::UI::Controls::WM_MOUSELEAVE => {
            INLINE_HOVER.set(0);
            INLINE_HINT.with(|value| value.borrow_mut().clear());
            let mut client = RECT::default();
            let _ = GetClientRect(h, &mut client);
            let _ = InvalidateRect(h, Some(&inline_toolbar_rect(client.right)), false);
        }
        WM_LBUTTONUP => {
            let p = point(l);
            let mut client = RECT::default();
            let _ = GetClientRect(h, &mut client);
            match inline_toolbar_hit(client.right, p) {
                CMD_EXIT => {
                    let _ = DestroyWindow(h);
                }
                CMD_PIN => {
                    pin_inline_window(h, !INLINE_PINNED.get());
                    INLINE_HINT.with(|value| {
                        *value.borrow_mut() = if INLINE_PINNED.get() {
                            "Закреплено".into()
                        } else {
                            "Закреплено: нет".into()
                        }
                    });
                    let _ = InvalidateRect(h, Some(&inline_toolbar_rect(client.right)), false);
                }
                CMD_COPY => {
                    copy_inline_translation(h);
                }
                _ => {}
            }
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(h, &mut ps);
            let mut client = RECT::default();
            let _ = GetClientRect(h, &mut client);
            let background = CreateSolidBrush(COLOR_CANVAS);
            FillRect(dc, &client, background);
            let _ = DeleteObject(HGDIOBJ(background.0 as *mut _));
            let frame = INLINE_FRAME.with(|value| value.borrow().clone());
            if let Some(frame) = frame.as_ref() {
                let info = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: 40,
                        biWidth: frame.width,
                        biHeight: -frame.height,
                        biPlanes: 1,
                        biBitCount: 32,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let (image_left, image_top, image_right, image_bottom) =
                    image_display_rect(frame.width, frame.height, client.right, client.bottom);
                let _ = StretchDIBits(
                    dc,
                    image_left,
                    image_top,
                    image_right - image_left,
                    image_bottom - image_top,
                    0,
                    0,
                    frame.width,
                    frame.height,
                    Some(frame.blurred_pixels.as_ptr() as *const std::ffi::c_void),
                    &info,
                    DIB_RGB_COLORS,
                    SRCCOPY,
                );
            }
            let header = RECT {
                left: 0,
                top: 0,
                right: client.right,
                bottom: INLINE_HEADER_HEIGHT,
            };
            let header_brush = CreateSolidBrush(COLOR_NAVY);
            FillRect(dc, &header, header_brush);
            let _ = DeleteObject(HGDIOBJ(header_brush.0 as *mut _));
            draw_label(
                dc,
                "SnapTr",
                RECT {
                    left: 16,
                    top: 0,
                    right: client.right - 44,
                    bottom: INLINE_HEADER_HEIGHT,
                },
                -16,
                600,
                COLORREF(0x00ffffff),
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );
            let mut close = wide("×");
            let mut close_rect = RECT {
                left: client.right - 42,
                top: 2,
                right: client.right - 8,
                bottom: 30,
            };
            let _ = SetBkMode(dc, TRANSPARENT);
            let _ = SetTextColor(dc, COLORREF(0x00ffffff));
            let _ = DrawTextW(
                dc,
                &mut close,
                &mut close_rect,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            let pin_x = client.right - 72;
            let copy_x = client.right - 120;
            let toolbar_bg = CreateSolidBrush(COLOR_PANEL);
            for (id, x) in [(CMD_PIN, pin_x), (CMD_COPY, copy_x)] {
                let button = RECT {
                    left: x - 17,
                    top: 5,
                    right: x + 17,
                    bottom: 32,
                };
                if INLINE_HOVER.get() == id {
                    FillRect(dc, &button, toolbar_bg);
                }
            }
            let _ = DeleteObject(HGDIOBJ(toolbar_bg.0 as *mut _));
            let icon_pen = CreatePen(PS_SOLID, 2, COLOR_TEXT);
            let old_pen = SelectObject(dc, icon_pen);
            let pin_head = CreateSolidBrush(COLOR_ACCENT);
            let previous_brush = SelectObject(dc, pin_head);
            let _ = Ellipse(dc, pin_x - 5, 11, pin_x + 5, 20);
            let _ = SelectObject(dc, previous_brush);
            let _ = DeleteObject(HGDIOBJ(pin_head.0 as *mut _));
            let _ = MoveToEx(dc, pin_x + 2, 19, None);
            let _ = LineTo(dc, pin_x - 4, 27);
            let _ = MoveToEx(dc, pin_x - 4, 27, None);
            let _ = LineTo(dc, pin_x - 7, 31);
            let _ = MoveToEx(dc, pin_x - 8, 25, None);
            let _ = LineTo(dc, pin_x, 28);
            let _ = MoveToEx(dc, copy_x - 5, 9, None);
            let _ = LineTo(dc, copy_x + 5, 9);
            let _ = LineTo(dc, copy_x + 5, 22);
            let _ = LineTo(dc, copy_x - 5, 22);
            let _ = LineTo(dc, copy_x - 5, 9);
            let _ = Rectangle(dc, copy_x - 10, 14, copy_x, 29);
            let _ = SelectObject(dc, old_pen);
            let _ = DeleteObject(HGDIOBJ(icon_pen.0 as *mut _));
            let hover_hint = INLINE_HINT.with(|value| value.borrow().clone());
            let hint = if !hover_hint.is_empty() {
                hover_hint
            } else {
                match INLINE_HOVER.get() {
                    CMD_PIN if INLINE_PINNED.get() => "Открепить".into(),
                    CMD_PIN => "Закреп".into(),
                    CMD_COPY => "Копировать всё".into(),
                    _ => String::new(),
                }
            };
            if !hint.is_empty() {
                let (hint_center, tooltip) = match INLINE_HOVER.get() {
                    CMD_PIN => (pin_x, hint.as_str()),
                    CMD_COPY => (copy_x, hint.as_str()),
                    _ => (client.right - 190, hint.as_str()),
                };
                draw_label(
                    dc,
                    tooltip,
                    RECT {
                        left: hint_center - 55,
                        top: 0,
                        right: hint_center + 55,
                        bottom: 10,
                    },
                    -10,
                    500,
                    COLOR_TEXT,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
            }
            let _ = EndPaint(h, &ps);
        }
        WM_NCDESTROY => {
            INLINE.set(0);
            INLINE_FRAME.with(|value| *value.borrow_mut() = None);
            INLINE_PINNED.set(false);
            INLINE_EDIT.set(0);
            INLINE_FONT_SIZE.set(0);
            let font = INLINE_FONT.replace(0);
            if font != 0 {
                let _ = DeleteObject(HGDIOBJ(font as *mut _));
            }
        }
        _ => return DefWindowProcW(h, m, w, l),
    }
    LRESULT(0)
}

unsafe extern "system" fn preview_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_ERASEBKGND => return LRESULT(1),
        WM_SIZE => {
            let p = point(l);
            if let Ok(button) = GetDlgItem(h, CMD_PIN as i32) {
                let _ = MoveWindow(button, (p.x - 222).max(16), 12, 206, 40, true);
            }
        }
        WM_COMMAND if w.0 & 0xffff == CMD_PIN => {
            let pinned = !PREVIEW_PINNED.get();
            PREVIEW_PINNED.set(pinned);
            set_pinned(h, pinned);
            if let Ok(button) = GetDlgItem(h, CMD_PIN as i32) {
                let _ = InvalidateRect(button, None, true);
            }
        }
        WM_DRAWITEM if l.0 != 0 => {
            let item = &mut *(l.0 as *mut windows::Win32::UI::Controls::DRAWITEMSTRUCT);
            if item.CtlID as usize == CMD_PIN {
                let selected = item.itemState.0 & windows::Win32::UI::Controls::ODS_SELECTED.0 != 0;
                let fill = if selected {
                    COLORREF(0x00413b35)
                } else {
                    COLOR_PANEL
                };
                let brush = CreateSolidBrush(fill);
                let pen = CreatePen(PS_SOLID, 1, COLOR_BORDER);
                let old_brush = SelectObject(item.hDC, brush);
                let old_pen = SelectObject(item.hDC, pen);
                let r = item.rcItem;
                let _ = RoundRect(item.hDC, r.left, r.top, r.right, r.bottom, 12, 12);
                let _ = SelectObject(item.hDC, old_brush);
                let _ = SelectObject(item.hDC, old_pen);
                let _ = DeleteObject(HGDIOBJ(brush.0 as *mut _));
                let _ = DeleteObject(HGDIOBJ(pen.0 as *mut _));
                let label = if PREVIEW_PINNED.get() {
                    "Открепить окно"
                } else {
                    "Закрепить поверх окон"
                };
                draw_label(
                    item.hDC,
                    label,
                    item.rcItem,
                    -14,
                    600,
                    COLOR_TEXT,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
                return LRESULT(1);
            }
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(h, &mut ps);
            let mut client = RECT::default();
            let _ = GetClientRect(h, &mut client);
            let background = CreateSolidBrush(COLOR_CANVAS);
            FillRect(dc, &client, background);
            let _ = DeleteObject(HGDIOBJ(background.0 as *mut _));
            let header = RECT {
                left: 0,
                top: 0,
                right: client.right,
                bottom: 64,
            };
            let navy = CreateSolidBrush(COLOR_NAVY);
            FillRect(dc, &header, navy);
            let _ = DeleteObject(HGDIOBJ(navy.0 as *mut _));
            let stripe = RECT {
                left: 0,
                top: 0,
                right: 5,
                bottom: client.bottom,
            };
            let accent = CreateSolidBrush(COLOR_ACCENT);
            FillRect(dc, &stripe, accent);
            let _ = DeleteObject(HGDIOBJ(accent.0 as *mut _));
            draw_label(
                dc,
                "Просмотр выделенной области",
                RECT {
                    left: 24,
                    top: 8,
                    right: client.right - 240,
                    bottom: 54,
                },
                -21,
                600,
                COLORREF(0x00ffffff),
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            PREVIEW_FRAME.with(|frame| {
                if let Some(frame) = frame.borrow().as_ref() {
                    let info = BITMAPINFO {
                        bmiHeader: BITMAPINFOHEADER {
                            biSize: 40,
                            biWidth: frame.width,
                            biHeight: -frame.height,
                            biPlanes: 1,
                            biBitCount: 32,
                            ..Default::default()
                        },
                        ..Default::default()
                    };
                    let area = RECT {
                        left: 20,
                        top: 80,
                        right: client.right - 20,
                        bottom: client.bottom - 20,
                    };
                    let available_w = (area.right - area.left).max(1);
                    let available_h = (area.bottom - area.top).max(1);
                    let scale = (available_w as f32 / frame.width as f32)
                        .min(available_h as f32 / frame.height as f32);
                    let width = (frame.width as f32 * scale) as i32;
                    let height = (frame.height as f32 * scale) as i32;
                    let x = area.left + (available_w - width) / 2;
                    let y = area.top + (available_h - height) / 2;
                    let _ = StretchDIBits(
                        dc,
                        x,
                        y,
                        width,
                        height,
                        0,
                        0,
                        frame.width,
                        frame.height,
                        Some(frame.pixels.as_ptr() as *const std::ffi::c_void),
                        &info,
                        DIB_RGB_COLORS,
                        SRCCOPY,
                    );
                }
            });
            let _ = EndPaint(h, &ps);
        }
        WM_NCDESTROY => {
            PREVIEW_WIN.set(0);
            PREVIEW_PINNED.set(false);
        }
        _ => return DefWindowProcW(h, m, w, l),
    }
    LRESULT(0)
}

unsafe extern "system" fn main_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        _ if m == TASKBAR.get() && m != 0 => {
            if let Some(n) = TRAY_DATA.take() {
                TRAY_ADDED.set(false);
                let _ = tray_restore(&n);
                TRAY_DATA.set(Some(n));
            }
        }
        WM_HOTKEY => overlay(),
        TRAY if l.0 as u32 == WM_LBUTTONDBLCLK => settings::open(h),
        TRAY if l.0 as u32 == WM_LBUTTONUP => settings::open(h),
        DONE => {
            let capture = *Box::from_raw(l.0 as *mut CaptureResult);
            if capture.generation != CAPTURE_GENERATION.get() {
                return LRESULT(0);
            }
            let CaptureResult {
                text,
                source_text,
                pixels,
                blurred_pixels,
                width,
                height,
                region,
                generation: _,
            } = capture;
            let can_translate = can_auto_translate(source_text.as_deref());
            SOURCE_TEXT.with(|text| *text.borrow_mut() = source_text);
            SOURCE_REGION.set(region);
            let frame = PreviewFrame {
                pixels: Arc::from(pixels),
                blurred_pixels: Arc::from(blurred_pixels),
                width,
                height,
            };
            PREVIEW_FRAME.with(|value| *value.borrow_mut() = Some(frame.clone()));
            if let Ok(button) = GetDlgItem(hw(RESULT.get()), CMD_PREVIEW as i32) {
                let _ = EnableWindow(button, true);
            }
            if let Ok(button) = GetDlgItem(hw(RESULT.get()), CMD_TRANSLATE as i32) {
                let _ = EnableWindow(button, can_translate);
            }
            if IsWindow(hw(PREVIEW_WIN.get())).as_bool() {
                let _ = InvalidateRect(hw(PREVIEW_WIN.get()), None, true);
            }
            if can_translate {
                translate_selected();
            } else {
                inline_translation(&text, region, frame);
            }
        }
        TRANSLATED => {
            let result = Box::from_raw(l.0 as *mut TranslationResult);
            if result.generation != CAPTURE_GENERATION.get() {
                return LRESULT(0);
            }
            if let Ok(button) = GetDlgItem(hw(RESULT.get()), CMD_TRANSLATE as i32) {
                let _ = EnableWindow(button, true);
            }
            match result.translation {
                Ok(text) => {
                    let frame = PREVIEW_FRAME.with(|frame| frame.borrow().clone());
                    if let Some(frame) = frame {
                        inline_translation(&text, result.region, frame);
                    }
                }
                Err(error) => {
                    let frame = PREVIEW_FRAME.with(|frame| frame.borrow().clone());
                    if let Some(frame) = frame {
                        inline_translation(
                            &format!("Не удалось перевести: {error}"),
                            result.region,
                            frame,
                        );
                    }
                }
            }
        }
        PREVIEW => open_preview(),
        TRAY if l.0 as u32 == WM_RBUTTONUP => {
            let menu = commands();
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            let _ = SetForegroundWindow(h);
            let _ = TrackPopupMenu(menu, TPM_LEFTALIGN, p.x, p.y, 0, h, None);
            let _ = DestroyMenu(menu);
        }
        WM_COMMAND => match w.0 & 0xffff {
            CMD_SELECT => overlay(),
            CMD_EXIT => PostQuitMessage(0),
            CMD_SETTINGS => settings::open(h),
            CMD_PREVIEW => open_preview(),
            CMD_TRANSLATE => translate_selected(),
            CMD_PIN => toggle_result_pin(),
            _ => {}
        },
        SHOW => settings::open(h),
        _ => return DefWindowProcW(h, m, w, l),
    }
    LRESULT(0)
}

/// Журнал запуска: %APPDATA%\SnapTr\log.txt
fn log(line: &str) {
    use std::io::Write;
    let dir =
        std::path::PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("SnapTr");
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("log.txt"))
    {
        let _ = writeln!(f, "{line}");
    }
}

fn main() {
    log("start 1.0.0");
    // Любой сбой показываем на экране, а не закрываемся молча
    std::panic::set_hook(Box::new(|info| unsafe {
        let t = wide(&format!("Сбой SnapTr:\n{info}"));
        MessageBoxW(None, PCWSTR(t.as_ptr()), w!("SnapTr"), MB_OK | MB_ICONERROR);
    }));
    unsafe {
        // Старые версии переводим в спокойное закрытие, без принудительного завершения процесса.
        if let Ok(old) = FindWindowW(w!("SnapMain"), None) {
            let _ = PostMessageW(old, WM_CLOSE, WPARAM(0), LPARAM(0));
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        if let Ok(other) = FindWindowW(w!("SnapMain5"), None) {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            log("already running");
            let _ = PostMessageW(other, SHOW, WPARAM(0), LPARAM(0));
            return;
        }
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let inst = GetModuleHandleW(None).unwrap();
        let icon = LoadIconW(inst, PCWSTR(1 as *const u16)).unwrap();
        for (name, proc) in [
            (
                w!("SnapMain5"),
                main_proc as unsafe extern "system" fn(_, _, _, _) -> _,
            ),
            (w!("SnapOverlay"), over_proc),
            (w!("SnapResult"), result_proc),
            (w!("SnapInline"), inline_proc),
            (w!("SnapPreview"), preview_proc),
        ] {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(proc),
                hInstance: inst.into(),
                lpszClassName: name,
                hIcon: icon,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap(),
                ..Default::default()
            });
        }
        let main = window(
            w!("SnapMain5"),
            Default::default(),
            Default::default(),
            [0; 4],
        );
        MAIN.set(main.0 as isize);
        let mut n = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: main,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_GUID,
            uCallbackMessage: TRAY,
            hIcon: icon,
            guidItem: TRAY_GUID,
            ..Default::default()
        };
        for (d, s) in n.szTip.iter_mut().zip("SnapTr 1.0.0".encode_utf16()) {
            *d = s;
        }
        TASKBAR.set(RegisterWindowMessageW(w!("TaskbarCreated")));
        TRAY_DATA.set(Some(n));
        TRAY_ADDED.set(false);
        // При входе в систему панель задач может быть ещё не готова: пробуем несколько раз
        let mut added = false;
        for _ in 0..5 {
            added = tray_restore(&n);
            if added {
                break;
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
        log(&format!("tray icon added: {added}"));
        if !settings::register(main, &settings::load()) {
            log("hotkey registration failed");
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let inline = hw(INLINE.get());
            if msg.message == WM_MOUSEWHEEL
                && GetKeyState(VK_CONTROL.0 as i32) < 0
                && IsWindow(inline).as_bool()
                && GetAncestor(msg.hwnd, GA_ROOT) == inline
            {
                let step = if (msg.wParam.0 >> 16) as i16 > 0 {
                    2
                } else {
                    -2
                };
                INLINE_FONT_STEP.set((INLINE_FONT_STEP.get() + step).clamp(-80, 80));
                let mut client = RECT::default();
                let _ = GetClientRect(inline, &mut client);
                resize_translation_edit(inline, client);
                continue;
            }
            if settings::dialog_message(&msg) {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = Shell_NotifyIconW(NIM_DELETE, &n);
        TRAY_ADDED.set(false);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use windows::core::w;

    use super::{
        blur_capture, can_auto_translate, image_display_rect, inline_drag_hit, inline_toolbar_hit,
        normalized_selection, selected_text_from_utf16, selected_translation_text,
        translation_selection, PreviewFrame, CMD_COPY, CMD_EXIT, CMD_PIN,
    };

    #[test]
    fn auto_translation_requires_nonempty_ocr_text() {
        assert!(can_auto_translate(Some("recognized text")));
        assert!(!can_auto_translate(None));
        assert!(!can_auto_translate(Some(" \t\n")));
    }

    #[test]
    fn result_overlay_keeps_the_original_capture_pixels() {
        let original = vec![0, 32, 64, 255, 255, 128, 0, 255];
        let preview = PreviewFrame {
            pixels: Arc::from(original.clone()),
            blurred_pixels: Arc::from(vec![16, 48, 64, 255, 192, 128, 0, 255]),
            width: 2,
            height: 1,
        };
        let overlay_frame = preview.clone();
        assert_eq!(&*overlay_frame.pixels, original);
        assert_eq!(&*preview.pixels, original);
    }

    #[test]
    fn blur_smooths_the_background_and_preserves_opaque_alpha() {
        let source = [0, 0, 0, 255, 90, 90, 90, 255, 180, 180, 180, 255];
        let blurred = blur_capture(&source, 3, 1, 1);
        assert_eq!(&blurred[0..4], &[30, 30, 30, 255]);
        assert_eq!(&blurred[4..8], &[90, 90, 90, 255]);
        assert_eq!(&blurred[8..12], &[150, 150, 150, 255]);
    }

    #[test]
    fn selected_translation_copy_uses_utf16_offsets_and_restores_newlines() {
        let text = "перевод\r\nстрока".encode_utf16().collect::<Vec<_>>();
        assert_eq!(
            selected_text_from_utf16(&text, 9, 15).as_deref(),
            Some("строка")
        );
        assert_eq!(selected_text_from_utf16(&text, 9, 50), None);
        assert_eq!(selected_text_from_utf16(&text, 4, 4), None);
        assert_eq!(
            selected_text_from_utf16(&text, 15, 9).as_deref(),
            Some("строка")
        );
        assert_eq!(normalized_selection(15, 9, text.len()), Some((9, 15)));
        assert_eq!(normalized_selection(9, 50, text.len()), None);
    }

    #[test]
    fn full_translation_copy_keeps_all_lines_and_normalizes_newlines() {
        let text = "Первая строка\r\nВторая строка"
            .encode_utf16()
            .collect::<Vec<_>>();
        assert_eq!(
            super::translation_text_from_utf16(&text),
            "Первая строка\nВторая строка"
        );
    }

    #[test]
    fn auto_copy_follows_a_new_nonempty_mouse_selection() {
        assert!(super::selection_changed((0, 0), (2, 8)));
        assert!(super::selection_changed((2, 8), (9, 14)));
        assert!(!super::selection_changed((2, 8), (8, 2)));
        assert!(!super::selection_changed((2, 8), (5, 5)));
        assert!(!super::selection_changed((0, 0), (5, 5)));
        assert!(super::should_auto_copy_selection(
            Some((2, 8)),
            (2, 8),
            true
        ));
        assert!(!super::should_auto_copy_selection(
            Some((2, 8)),
            (2, 8),
            false
        ));
        assert!(!super::should_auto_copy_selection(
            Some((2, 8)),
            (5, 5),
            true
        ));
    }

    #[test]
    fn losing_edit_focus_hides_the_highlight_without_losing_selected_text() {
        unsafe {
            let parent = super::CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                w!(""),
                super::WS_POPUP,
                0,
                0,
                320,
                160,
                None,
                None,
                super::GetModuleHandleW(None).unwrap(),
                None,
            )
            .unwrap();
            let edit = super::CreateWindowExW(
                Default::default(),
                w!("EDIT"),
                w!(""),
                super::WS_CHILD
                    | super::WINDOW_STYLE((super::ES_MULTILINE | super::ES_READONLY) as u32),
                0,
                0,
                320,
                160,
                parent,
                None,
                super::GetModuleHandleW(None).unwrap(),
                None,
            )
            .unwrap();
            let text = super::wide("0123456789abcdefghij");
            let _ = super::SetWindowTextW(edit, super::PCWSTR(text.as_ptr()));
            let old_proc = super::SetWindowLongPtrW(
                edit,
                super::GWLP_WNDPROC,
                super::translation_edit_proc as *const () as usize as isize,
            );
            assert_ne!(old_proc, 0);
            super::INLINE_EDIT_ORIGINAL_PROC.set(old_proc);
            let _ = super::SendMessageW(
                edit,
                0x00b1,
                windows::Win32::Foundation::WPARAM(2),
                windows::Win32::Foundation::LPARAM(8),
            );
            let _ = super::SendMessageW(
                edit,
                super::WM_LBUTTONUP,
                windows::Win32::Foundation::WPARAM(0),
                windows::Win32::Foundation::LPARAM(0),
            );
            assert_eq!(super::GetFocus(), parent);
            assert!(super::repaint_translation_area(parent, edit));
            assert_eq!(translation_selection(edit), (2, 8));
            assert_eq!(selected_translation_text(edit), "234567");
            let _ = super::DestroyWindow(parent);
        }
    }

    #[test]
    fn only_the_overlay_title_area_starts_a_window_drag() {
        let window = windows::Win32::Foundation::RECT {
            left: 100,
            top: 200,
            right: 500,
            bottom: 500,
        };
        assert!(inline_drag_hit(
            window,
            windows::Win32::Foundation::POINT { x: 300, y: 220 }
        ));
        assert!(!inline_drag_hit(
            window,
            windows::Win32::Foundation::POINT { x: 300, y: 275 }
        ));
    }

    #[test]
    fn resized_background_covers_the_window_without_letterboxing() {
        let rect = image_display_rect(1600, 900, 800, 500);
        assert_eq!(rect, (-16, 32, 816, 500));
        let rect = image_display_rect(900, 1600, 800, 500);
        assert_eq!(rect, (0, -445, 800, 977));
    }

    #[test]
    fn translation_edit_uses_the_entire_resized_content_area() {
        let rect = super::translation_edit_rect(windows::Win32::Foundation::RECT {
            left: 0,
            top: 0,
            right: 320,
            bottom: 640,
        });
        assert_eq!(rect.left, 12);
        assert_eq!(rect.top, 42);
        assert_eq!(rect.right, 308);
        assert_eq!(rect.bottom, 630);
    }

    #[test]
    fn sticker_toolbar_reserves_pin_copy_and_close_hit_targets() {
        assert_eq!(
            inline_toolbar_hit(600, windows::Win32::Foundation::POINT { x: 528, y: 25 }),
            CMD_PIN
        );
        assert_eq!(
            inline_toolbar_hit(600, windows::Win32::Foundation::POINT { x: 480, y: 25 }),
            CMD_COPY
        );
        assert_eq!(
            inline_toolbar_hit(600, windows::Win32::Foundation::POINT { x: 580, y: 25 }),
            CMD_EXIT
        );
    }

    #[test]
    fn toolbar_repaint_is_confined_to_the_header() {
        let rect = super::inline_toolbar_rect(600);
        assert_eq!(rect.left, 400);
        assert_eq!(rect.top, 0);
        assert_eq!(rect.right, 600);
        assert_eq!(rect.bottom, super::INLINE_HEADER_HEIGHT);
    }

    #[test]
    fn translated_text_uses_the_full_image_area_and_keeps_small_insets() {
        let area = super::translation_text_rect(windows::Win32::Foundation::RECT {
            left: 20,
            top: 80,
            right: 780,
            bottom: 500,
        });
        assert_eq!(area.left, 32);
        assert_eq!(area.top, 90);
        assert_eq!(area.right, 768);
        assert_eq!(area.bottom, 490);
    }

    #[test]
    fn borderless_sticker_edges_support_resize_hit_targets() {
        let window = windows::Win32::Foundation::RECT {
            left: 100,
            top: 200,
            right: 700,
            bottom: 600,
        };
        assert_eq!(
            super::inline_resize_hit(
                window,
                windows::Win32::Foundation::POINT { x: 100, y: 200 },
                8,
            ),
            Some(windows::Win32::UI::WindowsAndMessaging::HTTOPLEFT as i32)
        );
        assert_eq!(
            super::inline_resize_hit(
                window,
                windows::Win32::Foundation::POINT { x: 400, y: 599 },
                8,
            ),
            Some(windows::Win32::UI::WindowsAndMessaging::HTBOTTOM as i32)
        );
        assert_eq!(
            super::inline_resize_hit(
                window,
                windows::Win32::Foundation::POINT { x: 400, y: 400 },
                8,
            ),
            None
        );
    }
}
