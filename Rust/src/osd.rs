use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

static mut OSD_TEXT: String = String::new();
static mut OSD_SCALE: f32 = 1.0;

extern "system" fn osd_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let brush = CreateSolidBrush(COLORREF(0x00202020));
                FillRect(hdc, &rc, brush);
                let _ = DeleteObject(brush.into());

                let mut lf: LOGFONTW = std::mem::zeroed();
                lf.lfHeight = -((36.0 * OSD_SCALE) as i32);
                lf.lfWeight = 600;
                lf.lfCharSet = FONT_CHARSET(1); // DEFAULT_CHARSET
                let face: Vec<u16> = "Segoe UI".encode_utf16().collect();
                for (i, c) in face.iter().enumerate() {
                    lf.lfFaceName[i] = *c;
                }
                let font = CreateFontIndirectW(&lf);
                let old = SelectObject(hdc, font.into());
                SetBkMode(hdc, TRANSPARENT);
                SetTextColor(hdc, COLORREF(0x00FFFFFF));
                let mut text: Vec<u16> = OSD_TEXT.encode_utf16().collect();
                let mut rc2 = rc;
                DrawTextW(hdc, &mut text, &mut rc2, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                SelectObject(hdc, old);
                let _ = DeleteObject(font.into());
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_TIMER => {
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => LRESULT(0),
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

pub fn show(text: &str) {
    unsafe {
        OSD_TEXT = text.to_string();
        let hinstance = GetModuleHandleW(None).unwrap_or_default();
        let cls = w!("MiControlOsdRust");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(osd_wndproc),
            hInstance: hinstance.into(),
            lpszClassName: cls,
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);

        let sw = GetSystemMetrics(SM_CXSCREEN);
        let sh = GetSystemMetrics(SM_CYSCREEN);
        let scale = windows::Win32::UI::HiDpi::GetDpiForSystem() as f32 / 96.0;
        OSD_SCALE = scale;
        let width = (520.0 * scale) as i32;
        let height = (110.0 * scale) as i32;
        let x = (sw - width) / 2;
        let y = (sh - height) / 2;

        let hwnd = match CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE,
            cls,
            w!(""),
            WS_POPUP,
            x,
            y,
            width,
            height,
            None,
            None,
            Some(hinstance.into()),
            None,
        ) {
            Ok(h) => h,
            Err(_) => return,
        };
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 220, LWA_ALPHA);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = SetTimer(Some(hwnd), 1, 1500, None);
    }
}






