# QuickOCR

> Lightweight, offline screen-region OCR for Windows 11 — written in Rust.

QuickOCR lets you select text anywhere on your screen and copy the recognized result straight to the clipboard. It stays in the system tray, wakes on a configurable global key, and uses Windows' built-in OCR engine locally.

## Features

- **Fast to invoke:** `F14` is the default shortcut. Change it from the tray menu to any single keyboard key, including `F14`–`F24`.
- **Simple capture:** drag a rectangle over the text with a crosshair cursor. Press `Esc` or right-click to cancel.
- **Local OCR:** uses `Windows.Media.Ocr` and the OCR languages installed in your Windows user profile.
- **Clipboard-ready:** recognized text is copied directly to the clipboard; no extra results window to dismiss.
- **Quiet while idle:** no polling loop or continuous screen capture. The global keyboard hook waits for input; capture and OCR run only when requested.
- **Tray controls:** start a capture, change the shortcut, toggle sign-in startup, or quit from the system tray.
- **Privacy by design:** selected pixels are held temporarily in memory for OCR. QuickOCR does not save screenshots or send screen data over the network.
- **Open source:** distributed under the MIT License.

## Requirements

- Windows 11
- Rust 1.85 or newer (stable)
- An installed Windows OCR language package for the language in the selected text

Windows OCR uses the languages available to your user profile. Install or manage language features in **Settings → Time & language → Language & region**. OCR accuracy depends on the installed language support, image quality, and text clarity.

## Build and run

In PowerShell, from the project directory:

```powershell
cargo run --release
```

To build without launching:

```powershell
cargo build --release
```

The executable is written to `target\release\quickocr.exe`. QuickOCR starts without a console window and appears in the system tray.

## Use

1. Start QuickOCR. Its default global shortcut is **F14**.
2. Press the shortcut, then drag to select a screen region.
3. Release the mouse button. The recognized text is copied to the clipboard.
4. Paste it wherever you need it.

Press **Esc** or right-click during selection to close the overlay without copying.

Right-click the QuickOCR tray icon to change the shortcut, toggle startup at sign-in, start a capture manually, or exit the app. The shortcut is one key without modifiers; the configured key is intercepted so it won't also be typed into the active app.

## Startup and settings

The startup option adds or removes a per-user value under:

```text
HKCU\Software\Microsoft\Windows\CurrentVersion\Run
```

It does not require administrator privileges. The shortcut and tray settings are stored in:

```text
%APPDATA%\QuickOCR\settings.json
```

## Privacy

QuickOCR captures only the selected region, processes it with the local Windows OCR engine, and discards the image from memory after recognition. Screenshots are never written to disk, and the app has no network functionality. The recognized text remains in the clipboard because copying it is the requested action.

## Contributing

Bug reports and pull requests are welcome. Please include your Windows version, installed OCR language, and steps to reproduce when reporting an OCR or capture issue.

## License

QuickOCR is licensed under the [MIT License](LICENSE).
