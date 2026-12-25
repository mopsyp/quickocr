use std::{
    ffi::c_void,
    mem::size_of,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering},
    },
    thread,
};

use serde::{Deserialize, Serialize};
use windows::{
    Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap},
    Media::Ocr::OcrEngine,
    Storage::Streams::Buffer,
    Win32::{
        Foundation::{
            COLORREF, GlobalFree, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM,
        },
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, CreateCompatibleBitmap,
            CreateCompatibleDC, CreatePen, DIB_RGB_COLORS, DeleteDC, DeleteObject, EndPaint, GetDC,
            GetDIBits, GetStockObject, HALFTONE, HGDIOBJ, InvalidateRect, NULL_BRUSH, PAINTSTRUCT,
            PS_SOLID, R2_COPYPEN, SRCCOPY, SelectObject, SetBkMode, SetStretchBltMode,
            SetTextColor, StretchBlt, TRANSPARENT, TextOutW,
        },
        System::{
            DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
            LibraryLoader::GetModuleHandleW,
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
            Registry::{HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ},
            WinRT::{IBufferByteAccess, RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
        },
        UI::{
            Input::KeyboardAndMouse::SetCapture,
            Shell::{
                NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE,
                NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
            },
            WindowsAndMessaging::{
                CallNextHookEx, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
                DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, GetSystemMetrics,
                HC_ACTION, HHOOK, IDC_CROSS, IDI_APPLICATION, KBDLLHOOKSTRUCT, LWA_ALPHA,
                LoadCursorW, LoadIconW, MF_SEPARATOR, MF_STRING, MSG, MessageBoxW, PostMessageW,
                PostQuitMessage, RegisterClassW, SW_SHOW, SetForegroundWindow,
                SetLayeredWindowAttributes, SetWindowsHookExW, ShowWindow, TPM_BOTTOMALIGN,
                TPM_LEFTALIGN, TrackPopupMenu, TranslateMessage, UnhookWindowsHookEx,
                UnregisterClassW, WH_KEYBOARD_LL, WINDOW_EX_STYLE, WM_APP, WM_DESTROY, WM_KEYDOWN,
                WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP,
                WM_SETCURSOR, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_USER, WNDCLASSW, WS_EX_LAYERED,
                WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
            },
        },
    },
    core::{Interface, PCWSTR, w},
};

const APP_NAME: &str = "QuickOCR";
const WM_TRAY: u32 = WM_USER + 7;
const WM_START_CAPTURE: u32 = WM_APP + 1;
const WM_CANCEL_CAPTURE: u32 = WM_APP + 2;
const WM_OCR_DONE: u32 = WM_APP + 3;
const ID_CAPTURE: u32 = 1001;
const ID_SET_HOTKEY: u32 = 1002;
const ID_AUTOSTART: u32 = 1003;
const ID_ABOUT: u32 = 1004;
const ID_EXIT: u32 = 1005;
const TRAY_ID: u32 = 1;
const VK_ESCAPE_VALUE: u32 = 0x1B;

static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);
static OVERLAY_HWND: AtomicIsize = AtomicIsize::new(0);
static HOTKEY: AtomicU32 = AtomicU32::new(0x7D);
static CAPTURE_NEXT_KEY: AtomicBool = AtomicBool::new(false);
static HOTKEY_HELD: AtomicBool = AtomicBool::new(false);
static CONFIG: OnceLock<Mutex<Settings>> = OnceLock::new();
static SELECTION: OnceLock<Mutex<Selection>> = OnceLock::new();
static APP_INSTANCE: AtomicIsize = AtomicIsize::new(0);
static KEYBOARD_HOOK: AtomicIsize = AtomicIsize::new(0);

#[derive(Clone, Serialize, Deserialize)]
struct Settings {
    hotkey: u32,
    autostart: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            hotkey: 0x7D,
            autostart: false,
        }
    }
}

#[derive(Default)]
struct Selection {
    start: POINT,
    current: POINT,
    dragging: bool,
}

struct WinRtApartment;

impl WinRtApartment {
    fn initialize() -> windows::core::Result<Self> {
        unsafe {
            RoInitialize(RO_INIT_MULTITHREADED)?;
        }
        Ok(Self)
    }
}

impl Drop for WinRtApartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() };
    }
}

pub fn run() {
    if let Err(error) = run_inner() {
        show_message(&format!("QuickOCR nie mógł się uruchomić:\n{error}"));
    }
}

fn run_inner() -> windows::core::Result<()> {
    let settings = load_settings();
    HOTKEY.store(settings.hotkey, Ordering::Relaxed);
    let _ = CONFIG.set(Mutex::new(settings));
    let _ = SELECTION.set(Mutex::new(Selection::default()));

    unsafe {
        let instance = GetModuleHandleW(None)?;
        APP_INSTANCE.store(instance.0 as isize, Ordering::Relaxed);

        let _ = windows::Win32::UI::WindowsAndMessaging::SetProcessDPIAware();
        let window_class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance.into(),
            lpszClassName: w!("QuickOCRMainWindow"),
            ..Default::default()
        };
        if RegisterClassW(&window_class) == 0 {
            return Err(windows::core::Error::from_thread());
        }

        let overlay_class = WNDCLASSW {
            lpfnWndProc: Some(overlay_proc),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_CROSS)?,
            lpszClassName: w!("QuickOCROverlay"),
            ..Default::default()
        };
        if RegisterClassW(&overlay_class) == 0 {
            return Err(windows::core::Error::from_thread());
        }

        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("QuickOCRMainWindow"),
            w!("QuickOCR"),
            Default::default(),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        MAIN_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
        install_tray(hwnd)?;
        let hook = SetWindowsHookExW(
            WH_KEYBOARD_LL,
            Some(keyboard_proc),
            Some(instance.into()),
            0,
        )?;
        KEYBOARD_HOOK.store(hook.0 as isize, Ordering::Relaxed);

        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }

        uninstall_tray(hwnd);
        let hook = HHOOK(KEYBOARD_HOOK.swap(0, Ordering::Relaxed) as *mut c_void);
        if !hook.is_invalid() {
            let _ = UnhookWindowsHookEx(hook);
        }
        UnregisterClassW(w!("QuickOCROverlay"), Some(instance.into()))?;
        UnregisterClassW(w!("QuickOCRMainWindow"), Some(instance.into()))?;
    }
    Ok(())
}

unsafe extern "system" fn keyboard_proc(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let key = unsafe { *(data.0 as *const KBDLLHOOKSTRUCT) };
        let is_down = message.0 as u32 == WM_KEYDOWN || message.0 as u32 == WM_SYSKEYDOWN;
        let is_up = message.0 as u32 == WM_KEYUP || message.0 as u32 == WM_SYSKEYUP;

        if key.vkCode == VK_ESCAPE_VALUE && is_down && OVERLAY_HWND.load(Ordering::Relaxed) != 0 {
            post_to_main(WM_CANCEL_CAPTURE, 0);
            return LRESULT(1);
        }

        if is_down && CAPTURE_NEXT_KEY.swap(false, Ordering::AcqRel) {
            HOTKEY.store(key.vkCode, Ordering::Relaxed);
            HOTKEY_HELD.store(true, Ordering::Relaxed);
            post_to_main(WM_OCR_DONE, 3);
            return LRESULT(1);
        }

        if key.vkCode == HOTKEY.load(Ordering::Relaxed) {
            if is_up {
                HOTKEY_HELD.store(false, Ordering::Relaxed);
            } else if is_down {
                if !HOTKEY_HELD.swap(true, Ordering::AcqRel)
                    && OVERLAY_HWND.load(Ordering::Relaxed) == 0
                {
                    post_to_main(WM_START_CAPTURE, 0);
                }
                return LRESULT(1);
            }
        }
    }
    let hook = HHOOK(KEYBOARD_HOOK.load(Ordering::Relaxed) as *mut c_void);
    unsafe { CallNextHookEx(Some(hook), code, message, data) }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_TRAY if lparam.0 as u32 == WM_RBUTTONUP => {
            show_tray_menu(hwnd);
            LRESULT(0)
        }
        WM_TRAY if lparam.0 as u32 == WM_LBUTTONUP => {
            start_capture();
            LRESULT(0)
        }
        WM_START_CAPTURE => {
            start_capture();
            LRESULT(0)
        }
        WM_CANCEL_CAPTURE => {
            close_overlay();
            LRESULT(0)
        }
        WM_OCR_DONE => {
            if wparam.0 == 3 {
                let saved = CONFIG.get().is_some_and(|config| {
                    config.lock().is_ok_and(|mut config| {
                        config.hotkey = HOTKEY.load(Ordering::Relaxed);
                        save_settings(&config).is_ok()
                    })
                });
                update_tray_tooltip();
                if saved {
                    show_notification(
                        "Skrót zmieniony",
                        &format!("Nowy skrót: {}", key_name(HOTKEY.load(Ordering::Relaxed))),
                    );
                } else {
                    show_notification(
                        "Błąd zapisu ustawień",
                        "Skrót ustawiono tylko do końca tej sesji.",
                    );
                }
            } else {
                match wparam.0 {
                    1 => show_notification("QuickOCR", "Tekst rozpoznany i skopiowany do schowka."),
                    2 => {
                        show_notification("QuickOCR", "Nie udało się skopiować tekstu do schowka.")
                    }
                    _ => show_notification(
                        "QuickOCR",
                        "Nie znaleziono tekstu. Sprawdź, czy w Windows jest zainstalowany pakiet OCR.",
                    ),
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

unsafe extern "system" fn overlay_proc(
    hwnd: HWND,
    message: u32,
    _wparam: WPARAM,
    _lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_LBUTTONDOWN => {
            let mut point = POINT::default();
            unsafe { GetCursorPos(&mut point).ok() };
            if let Some(selection) = SELECTION.get()
                && let Ok(mut selection) = selection.lock()
            {
                selection.start = point;
                selection.current = point;
                selection.dragging = true;
            }
            unsafe { SetCapture(hwnd) };
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if let Some(selection) = SELECTION.get()
                && let Ok(mut selection) = selection.lock()
                && selection.dragging
            {
                let mut point = POINT::default();
                unsafe { GetCursorPos(&mut point).ok() };
                selection.current = point;
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let mut end = POINT::default();
            unsafe { GetCursorPos(&mut end).ok() };
            let start = if let Some(selection) = SELECTION.get() {
                if let Ok(mut selection) = selection.lock() {
                    selection.dragging = false;
                    selection.start
                } else {
                    POINT::default()
                }
            } else {
                POINT::default()
            };
            let _ = unsafe { DestroyWindow(hwnd) };
            OVERLAY_HWND.store(0, Ordering::Relaxed);
            let left = start.x.min(end.x);
            let top = start.y.min(end.y);
            let width = (start.x - end.x).unsigned_abs() as i32;
            let height = (start.y - end.y).unsigned_abs() as i32;
            if width >= 3 && height >= 3 {
                thread::spawn(move || {
                    let result = capture_and_recognize(left, top, width, height);
                    let status = match result {
                        Ok(text) if !text.trim().is_empty() => {
                            if copy_to_clipboard(&text).is_ok() {
                                1
                            } else {
                                2
                            }
                        }
                        _ => 0,
                    };
                    post_to_main(WM_OCR_DONE, status);
                });
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let _ = unsafe { DestroyWindow(hwnd) };
            OVERLAY_HWND.store(0, Ordering::Relaxed);
            LRESULT(0)
        }
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            let dc = unsafe { BeginPaint(hwnd, &mut paint) };
            let instruction = wide("Przeciągnij, aby zaznaczyć tekst — Esc anuluje");
            unsafe {
                let _ = SetBkMode(dc, TRANSPARENT);
                SetTextColor(dc, COLORREF(0x00FF_FFFF));
                let _ = TextOutW(dc, 24, 24, &instruction[..instruction.len() - 1]);
            }
            if let Some(selection) = SELECTION.get()
                && let Ok(selection) = selection.lock()
                && selection.dragging
            {
                let origin_x = unsafe {
                    GetSystemMetrics(windows::Win32::UI::WindowsAndMessaging::SM_XVIRTUALSCREEN)
                };
                let origin_y = unsafe {
                    GetSystemMetrics(windows::Win32::UI::WindowsAndMessaging::SM_YVIRTUALSCREEN)
                };
                let x1 = selection.start.x - origin_x;
                let y1 = selection.start.y - origin_y;
                let x2 = selection.current.x - origin_x;
                let y2 = selection.current.y - origin_y;
                let pen = unsafe { CreatePen(PS_SOLID, 2, COLORREF(0x0044_AAFF)) };
                let old = unsafe { SelectObject(dc, HGDIOBJ(pen.0)) };
                let brush = unsafe { GetStockObject(NULL_BRUSH) };
                let old_brush = unsafe { SelectObject(dc, brush) };
                let _ = unsafe { windows::Win32::Graphics::Gdi::SetROP2(dc, R2_COPYPEN) };
                let _ = unsafe { windows::Win32::Graphics::Gdi::Rectangle(dc, x1, y1, x2, y2) };
                unsafe {
                    SelectObject(dc, old);
                    SelectObject(dc, old_brush);
                    let _ = DeleteObject(HGDIOBJ(pen.0));
                }
            }
            let _ = unsafe { EndPaint(hwnd, &paint) };
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let cursor = unsafe { LoadCursorW(None, IDC_CROSS) };
            if let Ok(cursor) = cursor {
                unsafe { windows::Win32::UI::WindowsAndMessaging::SetCursor(Some(cursor)) };
            }
            LRESULT(1)
        }
        _ => unsafe { DefWindowProcW(hwnd, message, _wparam, _lparam) },
    }
}

fn start_capture() {
    if OVERLAY_HWND.load(Ordering::Relaxed) != 0 {
        return;
    }
    if let Some(selection) = SELECTION.get()
        && let Ok(mut selection) = selection.lock()
    {
        selection.dragging = false;
    }
    unsafe {
        let x = GetSystemMetrics(windows::Win32::UI::WindowsAndMessaging::SM_XVIRTUALSCREEN);
        let y = GetSystemMetrics(windows::Win32::UI::WindowsAndMessaging::SM_YVIRTUALSCREEN);
        let width = GetSystemMetrics(windows::Win32::UI::WindowsAndMessaging::SM_CXVIRTUALSCREEN);
        let height = GetSystemMetrics(windows::Win32::UI::WindowsAndMessaging::SM_CYVIRTUALSCREEN);
        let instance = HINSTANCE(APP_INSTANCE.load(Ordering::Relaxed) as *mut c_void);
        if let Ok(overlay) = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            w!("QuickOCROverlay"),
            w!("Zaznacz obszar — Esc anuluje"),
            WS_POPUP,
            x,
            y,
            width,
            height,
            None,
            None,
            Some(instance),
            None,
        ) {
            OVERLAY_HWND.store(overlay.0 as isize, Ordering::Relaxed);
            let _ = SetLayeredWindowAttributes(overlay, COLORREF(0), 85, LWA_ALPHA);
            let _ = ShowWindow(overlay, SW_SHOW);
            let _ = SetForegroundWindow(overlay);
        }
    }
}

fn close_overlay() {
    let raw = OVERLAY_HWND.swap(0, Ordering::Relaxed);
    if raw != 0 {
        let _ = unsafe { DestroyWindow(HWND(raw as *mut c_void)) };
    }
}

fn capture_and_recognize(x: i32, y: i32, width: i32, height: i32) -> windows::core::Result<String> {
    let _apartment = WinRtApartment::initialize()?;
    let engine = OcrEngine::TryCreateFromUserProfileLanguages()?;
    let max_dimension = OcrEngine::MaxImageDimension()? as i32;
    let scale = (max_dimension as f64 / width.max(height) as f64).min(1.0);
    let image_width = ((width as f64 * scale).round() as i32).max(1);
    let image_height = ((height as f64 * scale).round() as i32).max(1);
    let pixels = capture_region(x, y, width, height, image_width, image_height)?;
    unsafe {
        let buffer = Buffer::Create(pixels.len() as u32)?;
        buffer.SetLength(pixels.len() as u32)?;
        let access: IBufferByteAccess = buffer.cast()?;
        let destination = access.Buffer()?;
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), destination, pixels.len());
        let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
            &buffer,
            BitmapPixelFormat::Bgra8,
            image_width,
            image_height,
        )?;
        let result = engine.RecognizeAsync(&bitmap)?.join()?;
        Ok(result.Text()?.to_string())
    }
}

fn capture_region(
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    image_width: i32,
    image_height: i32,
) -> windows::core::Result<Vec<u8>> {
    unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() {
            return Err(windows::core::Error::from_thread());
        }
        let memory = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, image_width, image_height);
        if memory.is_invalid() || bitmap.is_invalid() {
            windows::Win32::Graphics::Gdi::ReleaseDC(None, screen);
            if !memory.is_invalid() {
                let _ = DeleteDC(memory);
            }
            if !bitmap.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
            }
            return Err(windows::core::Error::from_thread());
        }
        let old = SelectObject(memory, HGDIOBJ(bitmap.0));
        let _ = SetStretchBltMode(memory, HALFTONE);
        let copy = StretchBlt(
            memory,
            0,
            0,
            image_width,
            image_height,
            Some(screen),
            x,
            y,
            width,
            height,
            SRCCOPY,
        );
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: image_width,
                biHeight: -image_height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels = vec![0u8; image_width as usize * image_height as usize * 4];
        SelectObject(memory, old);
        let lines = GetDIBits(
            memory,
            bitmap,
            0,
            image_height as u32,
            Some(pixels.as_mut_ptr().cast::<c_void>()),
            &mut info,
            DIB_RGB_COLORS,
        );
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(memory);
        windows::Win32::Graphics::Gdi::ReleaseDC(None, screen);
        if !copy.as_bool() {
            return Err(windows::core::Error::from_thread());
        }
        if lines == 0 {
            return Err(windows::core::Error::from_thread());
        }
        Ok(pixels)
    }
}

fn copy_to_clipboard(text: &str) -> windows::core::Result<()> {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, wide.len() * size_of::<u16>())?;
        let pointer = GlobalLock(memory);
        if pointer.is_null() {
            let _ = GlobalFree(Some(memory));
            return Err(windows::core::Error::from_thread());
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), pointer.cast::<u16>(), wide.len());
        let _ = GlobalUnlock(memory);
        let mut opened = false;
        for _ in 0..8 {
            if OpenClipboard(None).is_ok() {
                opened = true;
                break;
            }
            thread::sleep(std::time::Duration::from_millis(15));
        }
        if !opened {
            let _ = GlobalFree(Some(memory));
            return Err(windows::core::Error::from_thread());
        }
        if let Err(error) = EmptyClipboard() {
            let _ = CloseClipboard();
            let _ = GlobalFree(Some(memory));
            return Err(error);
        }
        if let Err(error) = SetClipboardData(13, Some(HANDLE(memory.0))) {
            let _ = CloseClipboard();
            let _ = GlobalFree(Some(memory));
            return Err(error);
        }
        CloseClipboard()?;
    }
    Ok(())
}

fn install_tray(hwnd: HWND) -> windows::core::Result<()> {
    unsafe {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_ID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY,
            hIcon: LoadIconW(None, IDI_APPLICATION)?,
            ..Default::default()
        };
        set_wide(
            &mut data.szTip,
            &format!("QuickOCR — {}", key_name(HOTKEY.load(Ordering::Relaxed))),
        );
        if !Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
            return Err(windows::core::Error::from_thread());
        }
    }
    Ok(())
}

fn uninstall_tray(hwnd: HWND) {
    let data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ID,
        ..Default::default()
    };
    let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &data) };
}

fn show_tray_menu(hwnd: HWND) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            show_notification("QuickOCR", "Nie udało się otworzyć menu zasobnika.");
            return;
        };
        let settings = CONFIG
            .get()
            .and_then(|config| config.lock().ok().map(|s| s.clone()))
            .unwrap_or_default();
        let capture = wide("Zaznacz obszar");
        let hotkey = wide(&format!(
            "Ustaw skrót (obecnie {})",
            key_name(settings.hotkey)
        ));
        let startup = wide(if settings.autostart {
            "Autostart: włączony"
        } else {
            "Autostart: wyłączony"
        });
        let about = wide("O QuickOCR");
        let exit = wide("Zakończ");
        let _ = windows::Win32::UI::WindowsAndMessaging::AppendMenuW(
            menu,
            MF_STRING,
            ID_CAPTURE as usize,
            PCWSTR(capture.as_ptr()),
        );
        let _ = windows::Win32::UI::WindowsAndMessaging::AppendMenuW(
            menu,
            MF_STRING,
            ID_SET_HOTKEY as usize,
            PCWSTR(hotkey.as_ptr()),
        );
        let _ = windows::Win32::UI::WindowsAndMessaging::AppendMenuW(
            menu,
            MF_STRING,
            ID_AUTOSTART as usize,
            PCWSTR(startup.as_ptr()),
        );
        let _ = windows::Win32::UI::WindowsAndMessaging::AppendMenuW(
            menu,
            MF_SEPARATOR,
            0,
            PCWSTR::null(),
        );
        let _ = windows::Win32::UI::WindowsAndMessaging::AppendMenuW(
            menu,
            MF_STRING,
            ID_ABOUT as usize,
            PCWSTR(about.as_ptr()),
        );
        let _ = windows::Win32::UI::WindowsAndMessaging::AppendMenuW(
            menu,
            MF_STRING,
            ID_EXIT as usize,
            PCWSTR(exit.as_ptr()),
        );
        let mut point = POINT::default();
        let _ = GetCursorPos(&mut point);
        let _ = SetForegroundWindow(hwnd);
        let selected = TrackPopupMenu(
            menu,
            TPM_LEFTALIGN
                | TPM_BOTTOMALIGN
                | windows::Win32::UI::WindowsAndMessaging::TPM_RETURNCMD,
            point.x,
            point.y,
            None,
            hwnd,
            None,
        );
        let _ = DestroyMenu(menu);
        match selected.0 as u32 {
            ID_CAPTURE => start_capture(),
            ID_SET_HOTKEY => {
                CAPTURE_NEXT_KEY.store(true, Ordering::Release);
                show_notification("Ustaw skrót", "Naciśnij dowolny klawisz (np. F14–F24).");
            }
            ID_AUTOSTART => toggle_autostart(),
            ID_ABOUT => {
                let _ = MessageBoxW(
                    Some(hwnd),
                    w!("QuickOCR\nLokalne OCR ekranu dla Windows 11.\nObraz nie jest zapisywany."),
                    w!("O QuickOCR"),
                    windows::Win32::UI::WindowsAndMessaging::MB_OK,
                );
            }
            ID_EXIT => {
                let _ = DestroyWindow(hwnd);
            }
            _ => {}
        }
    }
}

fn toggle_autostart() {
    if let Some(config) = CONFIG.get()
        && let Ok(mut config) = config.lock()
    {
        let new_value = !config.autostart;
        let result = set_autostart(new_value);
        match result {
            Ok(()) => {
                config.autostart = new_value;
                if save_settings(&config).is_err() {
                    show_notification(
                        "QuickOCR",
                        "Autostart ustawiono, ale nie udało się zapisać konfiguracji.",
                    );
                } else {
                    show_notification(
                        "QuickOCR",
                        if new_value {
                            "Autostart włączony."
                        } else {
                            "Autostart wyłączony."
                        },
                    );
                }
            }
            Err(_) => show_notification("QuickOCR", "Nie udało się zmienić ustawienia autostartu."),
        }
    }
}

fn set_autostart(enabled: bool) -> windows::core::Result<()> {
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegSetValueExW,
    };
    let key_path = wide("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    let value_name = wide("QuickOCR");
    let mut key = HKEY::default();
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(key_path.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut key,
            None,
        )
    };
    if status.0 != 0 {
        return Err(windows::core::Error::from_thread());
    }
    let result = if enabled {
        let exe = std::env::current_exe().map_err(|_| windows::core::Error::from_thread())?;
        let command = format!("\"{}\"", exe.display());
        let data: Vec<u16> = command.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            RegSetValueExW(
                key,
                PCWSTR(value_name.as_ptr()),
                None,
                REG_SZ,
                Some(std::slice::from_raw_parts(
                    data.as_ptr().cast::<u8>(),
                    data.len() * size_of::<u16>(),
                )),
            )
        }
    } else {
        unsafe { RegDeleteValueW(key, PCWSTR(value_name.as_ptr())) }
    };
    let _ = unsafe { RegCloseKey(key) };
    if result.0 != 0 {
        Err(windows::core::Error::from_thread())
    } else {
        Ok(())
    }
}

fn load_settings() -> Settings {
    settings_path()
        .and_then(|path| std::fs::read(path).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn save_settings(settings: &Settings) -> std::io::Result<()> {
    let path = settings_path().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::NotFound, "APPDATA is unavailable")
    })?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let data = serde_json::to_vec_pretty(settings)
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    std::fs::write(path, data)
}

fn settings_path() -> Option<std::path::PathBuf> {
    std::env::var_os("APPDATA").map(|path| {
        std::path::PathBuf::from(path)
            .join(APP_NAME)
            .join("settings.json")
    })
}

fn show_notification(title: &str, message: &str) {
    let raw = MAIN_HWND.load(Ordering::Relaxed);
    if raw == 0 {
        return;
    }
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: HWND(raw as *mut c_void),
        uID: TRAY_ID,
        uFlags: NIF_INFO,
        dwInfoFlags: NIIF_INFO,
        ..Default::default()
    };
    set_wide(&mut data.szInfoTitle, title);
    set_wide(&mut data.szInfo, message);
    let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
}

fn update_tray_tooltip() {
    let raw = MAIN_HWND.load(Ordering::Relaxed);
    if raw == 0 {
        return;
    }
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: HWND(raw as *mut c_void),
        uID: TRAY_ID,
        uFlags: NIF_TIP,
        ..Default::default()
    };
    set_wide(
        &mut data.szTip,
        &format!("QuickOCR — {}", key_name(HOTKEY.load(Ordering::Relaxed))),
    );
    let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
}

fn post_to_main(message: u32, argument: usize) {
    let raw = MAIN_HWND.load(Ordering::Relaxed);
    if raw != 0 {
        unsafe {
            let _ = PostMessageW(
                Some(HWND(raw as *mut c_void)),
                message,
                WPARAM(argument),
                LPARAM(0),
            );
        }
    }
}

fn key_name(key: u32) -> String {
    match key {
        0x70..=0x87 => format!("F{}", key - 0x6F),
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(key).unwrap_or('?').to_string(),
        0x20 => "Spacja".to_owned(),
        0x1B => "Esc".to_owned(),
        0x09 => "Tab".to_owned(),
        0x0D => "Enter".to_owned(),
        0x08 => "Backspace".to_owned(),
        _ => format!("VK {key:02X}"),
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn set_wide<const N: usize>(target: &mut [u16; N], text: &str) {
    let encoded: Vec<u16> = text.encode_utf16().take(N.saturating_sub(1)).collect();
    target[..encoded.len()].copy_from_slice(&encoded);
    target[encoded.len()] = 0;
}

fn show_message(message: &str) {
    let body = wide(message);
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(body.as_ptr()),
            w!("QuickOCR"),
            windows::Win32::UI::WindowsAndMessaging::MB_OK
                | windows::Win32::UI::WindowsAndMessaging::MB_ICONERROR,
        );
    }
}
