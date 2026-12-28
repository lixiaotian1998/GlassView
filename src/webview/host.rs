use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use webview2_com::Microsoft::Web::WebView2::Win32::{
    CreateCoreWebView2EnvironmentWithOptions, GetAvailableCoreWebView2BrowserVersionString,
    ICoreWebView2, ICoreWebView2CompositionController, ICoreWebView2Controller,
    ICoreWebView2Controller2, ICoreWebView2Environment3, COREWEBVIEW2_COLOR,
    COREWEBVIEW2_MOUSE_EVENT_KIND, COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS,
    COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC,
};
use webview2_com::{
    CreateCoreWebView2CompositionControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler, WebMessageReceivedEventHandler,
};
use windows::core::{Interface, HSTRING, PCWSTR};
use windows::Win32::Foundation::{E_FAIL, E_NOINTERFACE, HWND, POINT, RECT};
use windows::Win32::Graphics::DirectComposition::IDCompositionVisual;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::WinRT::EventRegistrationToken;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, MessageBoxW, HCURSOR, IDYES, MB_DEFBUTTON1, MB_ICONWARNING, MB_SETFOREGROUND,
    MB_YESNO, SW_SHOW,
};

use crate::app::compare::CompareMode;
use crate::app::config::{
    BgPlate, ThemeMode, UpdateChannel, JPEG_QUALITY_DEFAULT, JPEG_QUALITY_MAX, JPEG_QUALITY_MIN,
};
use crate::app::folder_nav::SortMode;
use crate::editor::document::{
    BoxShape, CropAspect, EditorMode, MosaicMode, StrokeVariant, ToolKind,
};
use crate::io::stitch::{StitchBackground, StitchDirection};
use crate::render::glass::GlassRect;

const EMBEDDED_UI_HTML: &str = include_str!("../../ui/index.html");

/// Single source of truth for the UI version: `Cargo.toml` → `CARGO_PKG_VERSION` →
/// injected into the embedded HTML before WebView2 navigates to it.
pub fn render_embedded_ui() -> String {
    EMBEDDED_UI_HTML.replace("__APP_VERSION__", env!("CARGO_PKG_VERSION"))
}

#[derive(Clone, Copy, Debug)]
pub struct HitRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl HitRect {
    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }
}

#[derive(Clone, Debug)]
pub enum UiAction {
    UiReady,
    HitRegions(Vec<HitRect>),
    /// M1b-2: visible `.glass-clear` / `.glass-regular` surfaces in CSS pixels (x, y, w, h,
    /// corner radius). The window scales them by the DPI factor into physical client pixels
    /// for the DirectComposition glass layer. An empty list clears every glass slot.
    GlassRegions(Vec<GlassRect>),
    DragWindow,
    SetOpacity {
        window_opacity: f32,
        pill_opacity: f32,
        blur_radius: u32,
    },
    SetThemeMode(ThemeMode),
    SetBgPlate(BgPlate),
    SetAutoHide(bool),
    SetSingleInstance(bool),
    ResetSettings,
    TogglePin,
    Minimize,
    ToggleMaximize,
    Close,
    Prev,
    Next,
    ZoomIn,
    ZoomOut,
    ZoomFit,
    RotateCw,
    FlipH,
    OpenFile,
    /// v0.3.0: choose several images and open the original-size stitch dialog.
    OpenStitch,
    StitchRemove(usize),
    StitchMove {
        index: usize,
        delta: isize,
    },
    StitchSetDirection(StitchDirection),
    StitchSetBackground(StitchBackground),
    StitchConfirm,
    StitchCancel,
    StitchPaste,
    CopyImage,
    /// P1-1: Ctrl+V — paste the clipboard image (PNG / CF_DIBV5 / CF_DIB / CF_HDROP).
    PasteImage,
    /// Interactive floating paste overlay: replace the base image instead of stitching.
    PasteOverlayReplace,
    /// Interactive floating paste overlay: dismiss the floating pasted image.
    PasteOverlayCancel,
    /// Detach the clicked/right-clicked tile from a stitched canvas to re-stitch it.
    RestitchTile,
    ToggleAnim,
    OpenUri(String),
    // Phase 3: Vector Editor & Save Actions
    SetMode(EditorMode),
    SetTool(ToolKind),
    SetColor(u32),
    SetStrokeWidth(f32),
    SetBoxShape(BoxShape),
    SetMosaicMode(MosaicMode),
    SetStrokeVariant(StrokeVariant),
    SetTextBg(Option<u32>),
    /// P2-2: independent text font size (20..=72 px, stepped by 4 in the property bar).
    SetFontSize(f32),
    /// P2-2: callout badge radius (image px) preset chosen in the property bar.
    SetCalloutSize(f32),
    Undo,
    Redo,
    DeleteSelected,
    SetCropAspect(CropAspect),
    ApplyCrop,
    CancelCrop,
    ResetCrop,
    CommitText {
        edit_id: u64,
        text: String,
    },
    CancelText,
    Save,
    SaveAs,
    UnsavedChoice(String),
    // Phase 4: Native Updater, Release Notes & Onboarding Actions
    CheckUpdate,
    InstallUpdate,
    SetAutoCheckUpdates(bool),
    SetUpdateChannel(UpdateChannel),
    SetShowNotesAfterUpdate(bool),
    DismissUpdateVersion(String),
    OpenCurrentReleaseNotes,
    SetUpdateUrl(String),
    ResetUpdateUrl,
    OpenDefaultApps,
    RefreshDefaultApps,
    CompleteOnboarding,
    ReopenOnboarding,
    OpenDataDir,
    // P2-1: Filmstrip, info overlay, Recycle Bin & canvas context menu
    /// Toggles the bottom thumbnail filmstrip (persisted in `AppConfig`).
    ToggleFilmstrip,
    /// Opens `folder_nav.files[index]` (filmstrip tile click / keyboard jump).
    OpenFolderIndex(usize),
    /// Asks for thumbnails of the filmstrip indices the user can currently see.
    FilmstripThumbs {
        start: usize,
        count: usize,
    },
    /// Builds the file + EXIF info JSON for the current image (`I` key, context menu).
    RequestInfo,
    /// Moves the current file to the Recycle Bin (`Del` key, context menu).
    RecycleCurrent,
    /// Opens Explorer with the current file selected.
    RevealInExplorer,
    /// P2-1: user confirmed the glass "移入回收站" dialog for the pending file.
    ConfirmRecycle,
    /// P2-1: user cancelled the glass "移入回收站" dialog (Esc / 取消 / backdrop).
    CancelRecycle,
    /// P2-3: JPEG export quality slider (60..=100, default 92).
    SetJpegQuality(u32),
    /// P2-3: answer to the static-rasterization risk dialog for animated GIF/WebP and SVG
    /// saves: "copy" (另存为副本，推荐) | "continue" (仍继续) | "cancel" (取消).
    StaticSaveChoice(String),
    /// P2-5: the WebView mirrors whether a dismissible popover is on screen (EXIF info,
    /// settings, update card, custom color picker or the canvas context menu). The native
    /// `WM_KEYDOWN` Esc handler consults it so Esc closes the pop-over first and can never
    /// close the window from under an open popover.
    PopoverState(bool),
    /// P3-1: high-zoom pixel grid toggle (≥800%) — `G` key, context menu item, settings
    /// switch. Persisted in `AppConfig::pixel_grid`.
    SetPixelGrid(bool),
    /// P3-1: toggle the View-mode canvas colour eyedropper (`K` key / context menu item).
    ToggleEyedropper,
    /// P3-2: folder sort key — natural name order / modification time / byte size
    /// (settings segmented control + context-menu flyout). Persisted in `AppConfig`.
    SetSortMode(SortMode),
    /// P3-2: folder sort direction (`true` = ascending).
    SetSortAscending(bool),
    /// P3-2: slideshow interval step in milliseconds (2 s / 3 s / 5 s).
    SetSlideshowInterval(u32),
    /// P3-2: `F11` borderless fullscreen toggle.
    ToggleFullscreen,
    /// P3-2: `F5` slideshow start / stop.
    ToggleSlideshow,
    /// P3-2: `Space` pause / resume while a slideshow is running.
    ToggleSlideshowPause,
    /// P3-2: leave the slideshow (layered `Esc`, context menu).
    StopSlideshow,
    /// P3-3: 与下一张对比 — start (or re-target) the dual-image compare against the next
    /// picture of the folder in the given layout (split-wipe / side-by-side).
    CompareNext(CompareMode),
    /// P3-3: 选择图片对比… — pick the second picture with the native open dialog, then
    /// compare in the given layout.
    ComparePick(CompareMode),
    /// P3-3: switch the layout of the active compare (卷帘 / 并排 in the compare bar).
    SetCompareMode(CompareMode),
    /// P3-3: swap picture A and picture B.
    SwapCompare,
    /// P3-3: leave the compare view back to normal single-picture viewing.
    ExitCompare,
    /// P3-3: `V` — toggle compare-with-next (enters in split-wipe, leaves when comparing).
    ToggleCompare,
    /// P3-3: `Ctrl+P` / context menu 打印 — native print dialog + GDI print of the composite.
    Print,
}

pub struct WebViewHost {
    controller: Option<ICoreWebView2Controller>,
    comp_controller: Option<ICoreWebView2CompositionController>,
    webview: Option<ICoreWebView2>,
    hit_regions: Vec<HitRect>,
    pending_script: Option<String>,
    dpi_scale: f32,
}

impl WebViewHost {
    pub fn new(dpi_scale: f32) -> Rc<RefCell<Self>> {
        Rc::new(RefCell::new(Self {
            controller: None,
            comp_controller: None,
            webview: None,
            hit_regions: Vec::new(),
            pending_script: None,
            dpi_scale,
        }))
    }

    pub fn dpi_scale(&self) -> f32 {
        self.dpi_scale
    }

    pub fn set_dpi_scale(&mut self, scale: f32) {
        self.dpi_scale = scale.max(1.0);
    }

    pub fn focus_webview(&self) {
        if let Some(ctrl) = &self.controller {
            unsafe {
                let _ = ctrl.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
            }
        }
    }

    /// P1-2: re-binds the composition controller after the renderer was rebuilt (device
    /// loss). The old visual tree belonged to the dead composition device; the fresh
    /// renderer brings a new `webview_visual` that the WebView2 overlay must target, so the
    /// toolbar keeps painting over the rebuilt canvas instead of vanishing.
    pub fn set_root_visual(&self, visual: &IDCompositionVisual) {
        if let Some(comp) = &self.comp_controller {
            unsafe {
                let _ = comp.SetRootVisualTarget(visual);
            }
        }
    }

    pub fn init_async<F>(
        host_rc: Rc<RefCell<Self>>,
        hwnd: HWND,
        webview_visual: IDCompositionVisual,
        on_action: F,
    ) where
        F: Fn(UiAction) + 'static,
    {
        // P1-2: a missing WebView2 Runtime used to leave a button-less bare window. Check
        // for the Evergreen runtime first and, when it is absent, explain the situation in
        // a native dialog that offers Microsoft's official download page.
        if let Err(reason) = detect_webview2_runtime() {
            show_webview2_guidance(hwnd, reason);
            return;
        }

        let on_action = Rc::new(on_action);
        let user_data_dir = user_data_folder();
        let user_data_h = HSTRING::from(user_data_dir.as_os_str());

        let env_handler =
            CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |result, env| {
                if let Err(err) = result {
                    // P1-2: runtime detected but the environment could not be created —
                    // same native guidance, with the HRESULT in the message.
                    show_webview2_guidance(hwnd, classify_webview2_failure(err.code().0));
                    return Ok(());
                }
                let Some(env) = env else {
                    show_webview2_guidance(hwnd, WebView2Failure::EnvironmentFailed(E_FAIL.0));
                    return Ok(());
                };
                let Ok(env3) = env.cast::<ICoreWebView2Environment3>() else {
                    // Runtime too old for composition hosting (pre-Chromium WebView2).
                    show_webview2_guidance(
                        hwnd,
                        WebView2Failure::EnvironmentFailed(E_NOINTERFACE.0),
                    );
                    return Ok(());
                };

                let host_inner = host_rc.clone();
                let visual_inner = webview_visual.clone();
                let on_action_inner = on_action.clone();

                let ctrl_handler = CreateCoreWebView2CompositionControllerCompletedHandler::create(
                    Box::new(move |res, comp_ctrl| {
                        if let Err(err) = res {
                            show_webview2_guidance(hwnd, classify_webview2_failure(err.code().0));
                            return Ok(());
                        }
                        let Some(comp_ctrl) = comp_ctrl else {
                            show_webview2_guidance(
                                hwnd,
                                WebView2Failure::EnvironmentFailed(E_FAIL.0),
                            );
                            return Ok(());
                        };
                        unsafe {
                            let _ = comp_ctrl.SetRootVisualTarget(&visual_inner);

                            if let Ok(ctrl2) = comp_ctrl.cast::<ICoreWebView2Controller2>() {
                                let _ = ctrl2.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR {
                                    A: 0,
                                    R: 0,
                                    G: 0,
                                    B: 0,
                                });
                            }

                            let Ok(ctrl) = comp_ctrl.cast::<ICoreWebView2Controller>() else {
                                show_webview2_guidance(
                                    hwnd,
                                    WebView2Failure::EnvironmentFailed(E_NOINTERFACE.0),
                                );
                                return Ok(());
                            };

                            let mut rect = RECT::default();
                            let _ = GetClientRect(hwnd, &mut rect);
                            let _ = ctrl.SetBounds(rect);
                            let _ = ctrl.SetIsVisible(true);

                            if let Ok(wv) = ctrl.CoreWebView2() {
                                if let Ok(settings) = wv.Settings() {
                                    let _ = settings.SetAreDefaultContextMenusEnabled(false);
                                    let _ = settings.SetAreDevToolsEnabled(cfg!(debug_assertions));
                                    let _ = settings.SetIsStatusBarEnabled(false);
                                    let _ = settings.SetIsZoomControlEnabled(false);
                                }

                                let action_cb = on_action_inner.clone();
                                let msg_handler = WebMessageReceivedEventHandler::create(Box::new(
                                    move |_sender, args| {
                                        if let Some(args) = args {
                                            let mut raw = windows::core::PWSTR::null();
                                            if args.TryGetWebMessageAsString(&mut raw).is_ok()
                                                && !raw.is_null()
                                            {
                                                let s = raw.to_string().unwrap_or_default();
                                                windows::Win32::System::Com::CoTaskMemFree(Some(
                                                    raw.0 as *const _,
                                                ));
                                                if let Some(act) = parse_ui_action(&s) {
                                                    action_cb(act);
                                                }
                                            }
                                        }
                                        Ok(())
                                    },
                                ));
                                let mut token = EventRegistrationToken::default();
                                let _ = wv.add_WebMessageReceived(&msg_handler, &mut token);

                                let html_h = HSTRING::from(render_embedded_ui());
                                let _ = wv.NavigateToString(PCWSTR(html_h.as_ptr()));

                                let mut h = host_inner.borrow_mut();
                                h.controller = Some(ctrl);
                                h.comp_controller = Some(comp_ctrl);
                                h.webview = Some(wv);
                            } else {
                                // The controller exists but has no CoreWebView2 to drive:
                                // same guidance as any other environment failure.
                                show_webview2_guidance(
                                    hwnd,
                                    WebView2Failure::EnvironmentFailed(E_FAIL.0),
                                );
                            }
                        }
                        Ok(())
                    }),
                );

                unsafe {
                    let _ = env3.CreateCoreWebView2CompositionController(hwnd, &ctrl_handler);
                }
                Ok(())
            }));

        unsafe {
            let _ = CreateCoreWebView2EnvironmentWithOptions(
                PCWSTR::null(),
                PCWSTR(user_data_h.as_ptr()),
                None,
                &env_handler,
            );
        }
    }

    pub fn resize(&self, width: i32, height: i32) {
        if let Some(ctrl) = &self.controller {
            unsafe {
                let _ = ctrl.SetBounds(RECT {
                    left: 0,
                    top: 0,
                    right: width.max(1),
                    bottom: height.max(1),
                });
            }
        }
    }

    pub fn update_hit_regions(&mut self, rects: Vec<HitRect>) {
        self.hit_regions = rects;
    }

    pub fn is_point_in_ui(&self, phys_x: i32, phys_y: i32) -> bool {
        let css_x = (phys_x as f32 / self.dpi_scale).round() as i32;
        let css_y = (phys_y as f32 / self.dpi_scale).round() as i32;
        self.hit_regions.iter().any(|r| r.contains(css_x, css_y))
    }

    /// Returns the live cursor requested by the WebView2 composition controller (for
    /// hovering over HTML buttons, links, sliders, grab pills, etc.).
    pub fn cursor(&self) -> Option<HCURSOR> {
        let comp = self.comp_controller.as_ref()?;
        let mut hcur = HCURSOR::default();
        unsafe {
            if comp.Cursor(&mut hcur).is_ok() && !hcur.0.is_null() {
                Some(hcur)
            } else {
                None
            }
        }
    }

    pub fn send_mouse_input(
        &self,
        kind: COREWEBVIEW2_MOUSE_EVENT_KIND,
        keys: COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS,
        mouse_data: u32,
        phys_x: i32,
        phys_y: i32,
    ) {
        if let Some(comp) = &self.comp_controller {
            unsafe {
                let _ = comp.SendMouseInput(
                    kind,
                    keys,
                    mouse_data,
                    POINT {
                        x: phys_x,
                        y: phys_y,
                    },
                );
            }
        }
    }

    pub fn exec_script(&mut self, script: &str) {
        if let Some(wv) = &self.webview {
            let h = HSTRING::from(script);
            unsafe {
                let _ = wv.ExecuteScript(PCWSTR(h.as_ptr()), None);
            }
        } else {
            self.pending_script = Some(script.to_string());
        }
    }

    pub fn flush_pending_script(&mut self) {
        if let Some(s) = self.pending_script.take() {
            self.exec_script(&s);
        }
    }
}

fn user_data_folder() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        PathBuf::from(local).join("GlassView").join("WebView2Data")
    } else {
        std::env::temp_dir().join("GlassView_WebView2Data")
    }
}

// ---------------------------------------------------------------------------
// P1-2: WebView2 Runtime missing / environment creation failure guidance
// ---------------------------------------------------------------------------

/// Microsoft's official WebView2 download page (opened by the guidance dialog).
pub const WEBVIEW2_DOWNLOAD_URL: &str = "https://developer.microsoft.com/microsoft-edge/webview2/";

/// Caption of the native guidance dialog.
pub const WEBVIEW2_GUIDANCE_TITLE: &str = "琉璃看图 · 缺少 WebView2 运行时";

/// Why the WebView2 overlay could not start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebView2Failure {
    /// No Evergreen WebView2 Runtime is installed for this user / machine.
    RuntimeMissing,
    /// A runtime was found but the environment or composition controller failed (HRESULT).
    EnvironmentFailed(i32),
}

/// What the user picked in the native guidance dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebView2GuidanceChoice {
    /// One-click jump to Microsoft's official download page.
    OpenDownload,
    /// Keep using the app without the overlay (canvas + keyboard shortcuts only).
    BasicsOnly,
}

impl WebView2GuidanceChoice {
    /// Maps a `MessageBoxW(MB_YESNO)` result: only IDYES opens the download page; No,
    /// Cancel (Esc / close) or anything else means "continue with basic viewing".
    pub fn from_message_box_result(result: i32) -> Self {
        if result == IDYES.0 {
            WebView2GuidanceChoice::OpenDownload
        } else {
            WebView2GuidanceChoice::BasicsOnly
        }
    }
}

/// HRESULT_FROM_WIN32 codes the WebView2 loader returns when no runtime is installed.
const HR_FILE_NOT_FOUND: i32 = 0x8007_0002u32 as i32;
const HR_PATH_NOT_FOUND: i32 = 0x8007_0003u32 as i32;
const HR_NOT_FOUND: i32 = 0x8007_0490u32 as i32;

/// Classifies a WebView2 loader HRESULT: "not installed" codes become `RuntimeMissing`,
/// everything else is an environment failure that carries its HRESULT for the message.
pub fn classify_webview2_failure(hr: i32) -> WebView2Failure {
    if matches!(hr, HR_FILE_NOT_FOUND | HR_PATH_NOT_FOUND | HR_NOT_FOUND) {
        WebView2Failure::RuntimeMissing
    } else {
        WebView2Failure::EnvironmentFailed(hr)
    }
}

/// Body text of the native guidance dialog: says what is missing, what still works, and
/// names both actions (open the official download page / continue with basic viewing).
pub fn webview2_guidance_body(reason: WebView2Failure) -> String {
    let head = match reason {
        WebView2Failure::RuntimeMissing => {
            "缺少 Microsoft Edge WebView2 运行时，悬浮工具栏无法加载。".to_string()
        }
        WebView2Failure::EnvironmentFailed(hr) => format!(
            "Microsoft Edge WebView2 运行时初始化失败（错误码 0x{:08X}），悬浮工具栏无法加载。",
            hr as u32
        ),
    };
    format!(
        "{head}\n\n图片仍可正常查看、缩放与标注，但界面按钮暂不可用。\n\n是否前往微软官方下载页安装 WebView2 Runtime？\n· 点击「是」：前往官方下载\n· 点击「否」：仅基础看图"
    )
}

fn env_flag(name: &str) -> bool {
    matches!(
        std::env::var(name)
            .ok()
            .map(|v| v.trim().to_ascii_lowercase())
            .as_deref(),
        Some("1" | "true" | "yes" | "on")
    )
}

/// P1-2: checks whether an Evergreen WebView2 Runtime is installed for the current user and
/// returns its version string. `GLASSVIEW_FORCE_WEBVIEW2_MISSING=1` simulates a missing
/// runtime so the guidance dialog can be verified on a machine that has WebView2.
pub fn detect_webview2_runtime() -> Result<String, WebView2Failure> {
    if env_flag("GLASSVIEW_FORCE_WEBVIEW2_MISSING") {
        return Err(WebView2Failure::RuntimeMissing);
    }
    unsafe {
        let mut version = windows::core::PWSTR::null();
        match GetAvailableCoreWebView2BrowserVersionString(PCWSTR::null(), &mut version) {
            Ok(()) if !version.is_null() => {
                let text = version.to_string().unwrap_or_default();
                CoTaskMemFree(Some(version.0 as *const _));
                if text.is_empty() {
                    Err(WebView2Failure::RuntimeMissing)
                } else {
                    Ok(text)
                }
            }
            Ok(()) => Err(WebView2Failure::RuntimeMissing),
            Err(err) => Err(classify_webview2_failure(err.code().0)),
        }
    }
}

/// P1-2: native `MessageBoxW` guidance shown when WebView2 is missing or failed to start.
/// "是" opens Microsoft's official download page in the default browser; "否" leaves the
/// user in basic viewing mode. Either way the app keeps running — no bare window.
pub fn show_webview2_guidance(hwnd: HWND, reason: WebView2Failure) -> WebView2GuidanceChoice {
    eprintln!(
        "[GlassView] WebView2 unavailable ({}): showing native guidance dialog",
        match reason {
            WebView2Failure::RuntimeMissing => "runtime missing".to_string(),
            WebView2Failure::EnvironmentFailed(hr) =>
                format!("environment failed 0x{:08X}", hr as u32),
        }
    );
    let body = HSTRING::from(webview2_guidance_body(reason));
    let title = HSTRING::from(WEBVIEW2_GUIDANCE_TITLE);
    let result = unsafe {
        MessageBoxW(
            hwnd,
            PCWSTR(body.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON1 | MB_SETFOREGROUND,
        )
    };
    let choice = WebView2GuidanceChoice::from_message_box_result(result.0);
    if choice == WebView2GuidanceChoice::OpenDownload {
        open_webview2_download_page(hwnd);
    }
    choice
}

/// Opens Microsoft's official WebView2 page with the system default browser.
fn open_webview2_download_page(hwnd: HWND) {
    let url = HSTRING::from(WEBVIEW2_DOWNLOAD_URL);
    let result = unsafe {
        ShellExecuteW(
            hwnd,
            windows::core::w!("open"),
            PCWSTR(url.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOW,
        )
    };
    let code = result.0 as isize;
    if code > 32 {
        eprintln!("[GlassView] opened WebView2 download page: {WEBVIEW2_DOWNLOAD_URL}");
    } else {
        eprintln!("[GlassView] failed to open WebView2 download page (ShellExecuteW={code})");
    }
}

fn parse_ui_action(raw: &str) -> Option<UiAction> {
    let typ = extract_json_str(raw, "type")?;
    match typ.as_str() {
        "ui_ready" => Some(UiAction::UiReady),
        "drag_window" => Some(UiAction::DragWindow),
        "set_opacity" => Some(UiAction::SetOpacity {
            window_opacity: extract_json_f32(raw, "window_opacity").unwrap_or(0.78),
            pill_opacity: extract_json_f32(raw, "pill_opacity").unwrap_or(0.85),
            // Slider range is 8..=36 CSS px; anything else is clamped here as well as in
            // AppConfig::clamp so a hand-crafted message can never push a wild sigma.
            blur_radius: extract_json_i32(raw, "blur_radius")
                .unwrap_or(22)
                .clamp(8, 36) as u32,
        }),
        "set_theme_mode" => {
            let mode = extract_json_str(raw, "mode").unwrap_or_else(|| "system".to_string());
            Some(UiAction::SetThemeMode(ThemeMode::from_str(&mode)))
        }
        "set_bg_plate" => {
            let mode = extract_json_str(raw, "mode").unwrap_or_else(|| "checker".to_string());
            Some(UiAction::SetBgPlate(BgPlate::from_str(&mode)))
        }
        "set_auto_hide" => Some(UiAction::SetAutoHide(
            extract_json_bool(raw, "value").unwrap_or(true),
        )),
        "set_single_instance" => Some(UiAction::SetSingleInstance(
            extract_json_bool(raw, "value").unwrap_or(false),
        )),
        "reset_settings" => Some(UiAction::ResetSettings),
        "toggle_pin" => Some(UiAction::TogglePin),
        "minimize" => Some(UiAction::Minimize),
        "toggle_maximize" => Some(UiAction::ToggleMaximize),
        "close" => Some(UiAction::Close),
        "prev" => Some(UiAction::Prev),
        "next" => Some(UiAction::Next),
        "zoom_in" => Some(UiAction::ZoomIn),
        "zoom_out" => Some(UiAction::ZoomOut),
        "zoom_fit" => Some(UiAction::ZoomFit),
        "rotate_cw" => Some(UiAction::RotateCw),
        "flip_h" => Some(UiAction::FlipH),
        "open_file" => Some(UiAction::OpenFile),
        "open_stitch" => Some(UiAction::OpenStitch),
        "stitch_remove" => Some(UiAction::StitchRemove(
            extract_json_i64(raw, "index").unwrap_or(-1).max(0) as usize,
        )),
        "stitch_move" => Some(UiAction::StitchMove {
            index: extract_json_i64(raw, "index").unwrap_or(-1).max(0) as usize,
            delta: extract_json_i64(raw, "delta").unwrap_or(0) as isize,
        }),
        "stitch_set_direction" => Some(UiAction::StitchSetDirection(StitchDirection::from_str(
            &extract_json_str(raw, "direction").unwrap_or_default(),
        ))),
        "stitch_set_background" => Some(UiAction::StitchSetBackground(StitchBackground::from_str(
            &extract_json_str(raw, "background").unwrap_or_default(),
        ))),
        "stitch_confirm" => Some(UiAction::StitchConfirm),
        "stitch_cancel" => Some(UiAction::StitchCancel),
        "stitch_paste" => Some(UiAction::StitchPaste),
        "copy_image" => Some(UiAction::CopyImage),
        "paste_image" => Some(UiAction::PasteImage),
        "toggle_anim" => Some(UiAction::ToggleAnim),
        "open_uri" => Some(UiAction::OpenUri(extract_json_str(raw, "uri")?)),
        "hit_regions" => Some(UiAction::HitRegions(parse_hit_rects(raw))),
        "glass_regions" => Some(UiAction::GlassRegions(parse_glass_rects(raw))),
        // Phase 3 Editor
        "set_mode" => {
            let m = extract_json_str(raw, "mode")?;
            let mode = match m.as_str() {
                "annotate" => EditorMode::Annotate,
                "crop" => EditorMode::Crop,
                _ => EditorMode::View,
            };
            Some(UiAction::SetMode(mode))
        }
        "set_tool" => {
            let t = extract_json_str(raw, "tool")?;
            Some(UiAction::SetTool(ToolKind::from_str(&t)))
        }
        "set_color" => Some(UiAction::SetColor(
            // P2-2: the custom color picker sends arbitrary 24-bit RGB — mask off any
            // stray high bits so the value is always a clean 0xRRGGBB.
            (extract_json_i64(raw, "rgb").unwrap_or(0xF43F5E) as u32) & 0x00FF_FFFF,
        )),
        "set_stroke_width" => Some(UiAction::SetStrokeWidth(
            extract_json_f32(raw, "width").unwrap_or(4.0),
        )),
        // P2-2: independent font size (20..=72) and callout badge radius presets.
        "set_font_size" => Some(UiAction::SetFontSize(
            extract_json_f32(raw, "size")
                .unwrap_or(24.0)
                .clamp(20.0, 72.0),
        )),
        "set_callout_size" => Some(UiAction::SetCalloutSize(
            extract_json_f32(raw, "radius")
                .unwrap_or(28.0)
                .clamp(12.0, 64.0),
        )),
        "set_box_shape" => Some(UiAction::SetBoxShape(BoxShape::from_str(
            &extract_json_str(raw, "shape").unwrap_or_default(),
        ))),
        "set_mosaic_mode" => Some(UiAction::SetMosaicMode(MosaicMode::from_str(
            &extract_json_str(raw, "mode").unwrap_or_default(),
        ))),
        "set_stroke_variant" => Some(UiAction::SetStrokeVariant(StrokeVariant::from_str(
            &extract_json_str(raw, "variant").unwrap_or_default(),
        ))),
        "set_text_bg" => {
            let v = extract_json_i64(raw, "rgb").unwrap_or(-1);
            Some(UiAction::SetTextBg(if v < 0 {
                None
            } else {
                Some(v as u32)
            }))
        }
        "undo" => Some(UiAction::Undo),
        "redo" => Some(UiAction::Redo),
        "delete_selected" => Some(UiAction::DeleteSelected),
        "set_crop_aspect" => Some(UiAction::SetCropAspect(CropAspect::from_str(
            &extract_json_str(raw, "aspect").unwrap_or_default(),
        ))),
        "apply_crop" => Some(UiAction::ApplyCrop),
        "cancel_crop" => Some(UiAction::CancelCrop),
        "reset_crop" => Some(UiAction::ResetCrop),
        "commit_text" => Some(UiAction::CommitText {
            edit_id: extract_json_i64(raw, "edit_id").unwrap_or(0).max(0) as u64,
            text: extract_json_str_unescaped(raw, "text").unwrap_or_default(),
        }),
        "cancel_text" => Some(UiAction::CancelText),
        "save" => Some(UiAction::Save),
        "save_as" => Some(UiAction::SaveAs),
        "unsaved_choice" => Some(UiAction::UnsavedChoice(
            extract_json_str(raw, "choice").unwrap_or_else(|| "cancel".to_string()),
        )),
        "check_update" => Some(UiAction::CheckUpdate),
        "install_update" => Some(UiAction::InstallUpdate),
        "set_auto_check_updates" => Some(UiAction::SetAutoCheckUpdates(
            extract_json_bool(raw, "value").unwrap_or(true),
        )),
        "set_update_channel" => Some(UiAction::SetUpdateChannel(UpdateChannel::from_str(
            &extract_json_str(raw, "channel").unwrap_or_default(),
        ))),
        "set_show_notes_after_update" => Some(UiAction::SetShowNotesAfterUpdate(
            extract_json_bool(raw, "value").unwrap_or(true),
        )),
        "dismiss_update_version" => Some(UiAction::DismissUpdateVersion(
            extract_json_str(raw, "version").unwrap_or_default(),
        )),
        "open_current_release_notes" => Some(UiAction::OpenCurrentReleaseNotes),
        "set_update_url" => Some(UiAction::SetUpdateUrl(
            extract_json_str_unescaped(raw, "url").unwrap_or_default(),
        )),
        "reset_update_url" => Some(UiAction::ResetUpdateUrl),
        "open_default_apps" => Some(UiAction::OpenDefaultApps),
        "refresh_default_apps" => Some(UiAction::RefreshDefaultApps),
        "complete_onboarding" => Some(UiAction::CompleteOnboarding),
        "reopen_onboarding" => Some(UiAction::ReopenOnboarding),
        "open_data_dir" => Some(UiAction::OpenDataDir),
        // P2-1
        "toggle_filmstrip" => Some(UiAction::ToggleFilmstrip),
        "open_folder_index" => Some(UiAction::OpenFolderIndex(
            extract_json_i64(raw, "index").unwrap_or(-1).max(0) as usize,
        )),
        "filmstrip_thumbs" => Some(UiAction::FilmstripThumbs {
            start: extract_json_i64(raw, "start").unwrap_or(0).max(0) as usize,
            count: extract_json_i64(raw, "count").unwrap_or(0).clamp(0, 64) as usize,
        }),
        "request_info" => Some(UiAction::RequestInfo),
        "recycle_current" => Some(UiAction::RecycleCurrent),
        "reveal_in_explorer" => Some(UiAction::RevealInExplorer),
        "confirm_recycle" => Some(UiAction::ConfirmRecycle),
        "cancel_recycle" => Some(UiAction::CancelRecycle),
        // P2-3: export & save safety
        "set_jpeg_quality" => Some(UiAction::SetJpegQuality(
            extract_json_i32(raw, "quality")
                .unwrap_or(JPEG_QUALITY_DEFAULT as i32)
                .clamp(JPEG_QUALITY_MIN as i32, JPEG_QUALITY_MAX as i32) as u32,
        )),
        "static_save_choice" => Some(UiAction::StaticSaveChoice(
            extract_json_str(raw, "choice").unwrap_or_else(|| "cancel".to_string()),
        )),
        // P2-5: dismissible popover visibility mirror for the native Esc layering.
        "popover_state" => Some(UiAction::PopoverState(
            extract_json_bool(raw, "open").unwrap_or(false),
        )),
        // P3-1: high-zoom pixel grid toggle + View-mode colour eyedropper.
        "set_pixel_grid" => Some(UiAction::SetPixelGrid(
            extract_json_bool(raw, "value").unwrap_or(true),
        )),
        "toggle_eyedropper" => Some(UiAction::ToggleEyedropper),
        // P3-2: folder sort (key + direction), slideshow interval, F11 fullscreen, F5 slideshow.
        "set_sort_mode" => Some(UiAction::SetSortMode(SortMode::from_str(
            &extract_json_str(raw, "mode").unwrap_or_default(),
        ))),
        "set_sort_ascending" => Some(UiAction::SetSortAscending(
            extract_json_bool(raw, "value").unwrap_or(true),
        )),
        "set_slideshow_interval" => Some(UiAction::SetSlideshowInterval(
            extract_json_i64(raw, "ms").unwrap_or(3000).clamp(0, 60_000) as u32,
        )),
        "toggle_fullscreen" => Some(UiAction::ToggleFullscreen),
        "toggle_slideshow" => Some(UiAction::ToggleSlideshow),
        "toggle_slideshow_pause" => Some(UiAction::ToggleSlideshowPause),
        "stop_slideshow" => Some(UiAction::StopSlideshow),
        // P3-3: dual-image compare + native print.
        "compare_next" => Some(UiAction::CompareNext(CompareMode::from_str(
            &extract_json_str(raw, "mode").unwrap_or_default(),
        ))),
        "compare_pick" => Some(UiAction::ComparePick(CompareMode::from_str(
            &extract_json_str(raw, "mode").unwrap_or_default(),
        ))),
        "set_compare_mode" => Some(UiAction::SetCompareMode(CompareMode::from_str(
            &extract_json_str(raw, "mode").unwrap_or_default(),
        ))),
        "swap_compare" => Some(UiAction::SwapCompare),
        "exit_compare" => Some(UiAction::ExitCompare),
        "toggle_compare" => Some(UiAction::ToggleCompare),
        "print" => Some(UiAction::Print),
        "paste_overlay_replace" => Some(UiAction::PasteOverlayReplace),
        "paste_overlay_cancel" => Some(UiAction::PasteOverlayCancel),
        "restitch_tile" => Some(UiAction::RestitchTile),
        _ => None,
    }
}

fn find_json_val<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    let pat = format!("\"{key}\"");
    let start = s.find(&pat)? + pat.len();
    Some(s[start..].trim_start().strip_prefix(':')?.trim_start())
}

fn extract_json_str(s: &str, key: &str) -> Option<String> {
    let rest = find_json_val(s, key)?.strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

/// Parses a JSON string value handling `\n`, `\"`, `\\`, and `\uXXXX` escapes (needed for Chinese/multiline IME text).
fn extract_json_str_unescaped(s: &str, key: &str) -> Option<String> {
    let rest = find_json_val(s, key)?.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                '/' => out.push('/'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    if let Ok(code) = u32::from_str_radix(&hex, 16) {
                        if let Some(ch) = char::from_u32(code) {
                            out.push(ch);
                        }
                    }
                }
                other => out.push(other),
            },
            other => out.push(other),
        }
    }
    Some(out)
}

fn extract_json_i32(s: &str, key: &str) -> Option<i32> {
    let rest = find_json_val(s, key)?;
    let end = rest
        .find(|c: char| !c.is_ascii_digit() && c != '-')
        .unwrap_or(rest.len());
    rest[..end].parse::<i32>().ok()
}

fn extract_json_i64(s: &str, key: &str) -> Option<i64> {
    let rest = find_json_val(s, key)?;
    let end = rest
        .find(|c: char| !c.is_ascii_digit() && c != '-')
        .unwrap_or(rest.len());
    rest[..end].parse::<i64>().ok()
}

fn extract_json_f32(s: &str, key: &str) -> Option<f32> {
    let rest = find_json_val(s, key)?;
    let end = rest
        .find(|c: char| !c.is_ascii_digit() && c != '.' && c != '-')
        .unwrap_or(rest.len());
    rest[..end].parse::<f32>().ok()
}

fn extract_json_bool(s: &str, key: &str) -> Option<bool> {
    let rest = find_json_val(s, key)?;
    if rest.starts_with("true") {
        Some(true)
    } else if rest.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

fn parse_hit_rects(s: &str) -> Vec<HitRect> {
    let mut out = Vec::new();
    let Some(arr_start) = s.find('[') else {
        return out;
    };
    let Some(arr_end) = s.rfind(']') else {
        return out;
    };
    let slice = &s[arr_start + 1..arr_end];
    let mut pos = 0;
    while let Some(open) = slice[pos..].find('{') {
        let obj_start = pos + open;
        let Some(close) = slice[obj_start..].find('}') else {
            break;
        };
        let obj = &slice[obj_start + 1..obj_start + close];
        if let (Some(x), Some(y), Some(w), Some(h)) = (
            extract_json_i32(obj, "x"),
            extract_json_i32(obj, "y"),
            extract_json_i32(obj, "w"),
            extract_json_i32(obj, "h"),
        ) {
            out.push(HitRect { x, y, w, h });
        }
        pos = obj_start + close + 1;
    }
    out
}

/// Parses `{"rects":[{"x":..,"y":..,"w":..,"h":..,"r":..}, ...]}` from the UI's
/// `glass_regions` message. Values are CSS pixels and may be fractional or negative (an
/// element partly off the left edge). Entries missing x/y/w/h are skipped; rounding,
/// radius clamping and degenerate-rect rejection happen later in `glass::sanitize_glass_rect`.
fn parse_glass_rects(s: &str) -> Vec<GlassRect> {
    let mut out = Vec::new();
    let Some(arr_start) = s.find('[') else {
        return out;
    };
    let Some(arr_end) = s.rfind(']') else {
        return out;
    };
    if arr_end <= arr_start {
        return out;
    }
    let slice = &s[arr_start + 1..arr_end];
    let mut pos = 0;
    while let Some(open) = slice[pos..].find('{') {
        let obj_start = pos + open;
        let Some(close) = slice[obj_start..].find('}') else {
            break;
        };
        let obj = &slice[obj_start + 1..obj_start + close];
        if let (Some(x), Some(y), Some(w), Some(h)) = (
            extract_json_f32(obj, "x"),
            extract_json_f32(obj, "y"),
            extract_json_f32(obj, "w"),
            extract_json_f32(obj, "h"),
        ) {
            out.push(GlassRect {
                x,
                y,
                w,
                h,
                radius: extract_json_f32(obj, "r").unwrap_or(0.0),
            });
        }
        pos = obj_start + close + 1;
    }
    out
}

pub fn escape_js_string(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{IDCANCEL, IDNO};

    #[test]
    fn paste_image_message_parses() {
        // P1-1: both Ctrl+V entry points (native WM_KEYDOWN and the WebView keydown bridge)
        // funnel into the same `paste_image` message.
        assert!(matches!(
            parse_ui_action(r#"{"type":"paste_image"}"#),
            Some(UiAction::PasteImage)
        ));
        assert!(parse_ui_action(r#"{"type":"paste"}"#).is_none());
    }

    #[test]
    fn p2_1_messages_parse() {
        // Filmstrip toggle / tile click / lazy thumbnail range.
        assert!(matches!(
            parse_ui_action(r#"{"type":"toggle_filmstrip"}"#),
            Some(UiAction::ToggleFilmstrip)
        ));
        assert!(matches!(
            parse_ui_action(r#"{"type":"open_folder_index","index":7}"#),
            Some(UiAction::OpenFolderIndex(7))
        ));
        // A negative / missing index clamps to 0 instead of underflowing the usize.
        assert!(matches!(
            parse_ui_action(r#"{"type":"open_folder_index","index":-3}"#),
            Some(UiAction::OpenFolderIndex(0))
        ));
        assert!(matches!(
            parse_ui_action(r#"{"type":"open_folder_index"}"#),
            Some(UiAction::OpenFolderIndex(0))
        ));
        assert!(matches!(
            parse_ui_action(r#"{"type":"filmstrip_thumbs","start":4,"count":12}"#),
            Some(UiAction::FilmstripThumbs {
                start: 4,
                count: 12
            })
        ));
        // The range is capped so a hand-crafted message cannot queue hundreds of decodes.
        assert!(matches!(
            parse_ui_action(r#"{"type":"filmstrip_thumbs","start":0,"count":9999}"#),
            Some(UiAction::FilmstripThumbs {
                start: 0,
                count: 64
            })
        ));
        // Info overlay / Recycle Bin / Explorer reveal.
        assert!(matches!(
            parse_ui_action(r#"{"type":"request_info"}"#),
            Some(UiAction::RequestInfo)
        ));
        assert!(matches!(
            parse_ui_action(r#"{"type":"reset_update_url"}"#),
            Some(UiAction::ResetUpdateUrl)
        ));
        assert!(matches!(
            parse_ui_action(
                r#"{"type":"set_update_url","url":"https://cdn.example.com/latest.json"}"#
            ),
            Some(UiAction::SetUpdateUrl(url)) if url == "https://cdn.example.com/latest.json"
        ));
        assert!(matches!(
            parse_ui_action(r#"{"type":"recycle_current"}"#),
            Some(UiAction::RecycleCurrent)
        ));
        assert!(matches!(
            parse_ui_action(r#"{"type":"reveal_in_explorer"}"#),
            Some(UiAction::RevealInExplorer)
        ));
        // Glass Recycle-Bin confirmation dialog buttons.
        assert!(matches!(
            parse_ui_action(r#"{"type":"confirm_recycle"}"#),
            Some(UiAction::ConfirmRecycle)
        ));
        assert!(matches!(
            parse_ui_action(r#"{"type":"cancel_recycle"}"#),
            Some(UiAction::CancelRecycle)
        ));
        // P2-3: JPEG quality slider (60..=100, default 92) and the static-rasterization
        // risk dialog choices.
        let jq = |raw: &str| match parse_ui_action(raw) {
            Some(UiAction::SetJpegQuality(q)) => q,
            other => panic!("expected SetJpegQuality, got {other:?}"),
        };
        assert_eq!(jq(r#"{"type":"set_jpeg_quality","quality":80}"#), 80);
        assert_eq!(jq(r#"{"type":"set_jpeg_quality","quality":60}"#), 60);
        assert_eq!(jq(r#"{"type":"set_jpeg_quality","quality":100}"#), 100);
        // Out-of-range / missing values clamp into the slider range instead of erroring.
        assert_eq!(jq(r#"{"type":"set_jpeg_quality","quality":5}"#), 60);
        assert_eq!(jq(r#"{"type":"set_jpeg_quality","quality":999}"#), 100);
        assert_eq!(jq(r#"{"type":"set_jpeg_quality"}"#), 92);
        let choice = |raw: &str| match parse_ui_action(raw) {
            Some(UiAction::StaticSaveChoice(c)) => c,
            other => panic!("expected StaticSaveChoice, got {other:?}"),
        };
        assert_eq!(
            choice(r#"{"type":"static_save_choice","choice":"copy"}"#),
            "copy"
        );
        assert_eq!(
            choice(r#"{"type":"static_save_choice","choice":"continue"}"#),
            "continue"
        );
        assert_eq!(
            choice(r#"{"type":"static_save_choice","choice":"cancel"}"#),
            "cancel"
        );
        // Unknown choice text is passed through; the window treats anything but
        // copy/continue as cancel.
        assert_eq!(
            choice(r#"{"type":"static_save_choice","choice":"wat"}"#),
            "wat"
        );
        assert_eq!(choice(r#"{"type":"static_save_choice"}"#), "cancel");
        // P2-5: popover visibility mirror for the native Esc layering.
        let popover = |raw: &str| match parse_ui_action(raw) {
            Some(UiAction::PopoverState(open)) => Some(open),
            _ => None,
        };
        assert_eq!(
            popover(r#"{"type":"popover_state","open":true}"#),
            Some(true)
        );
        assert_eq!(
            popover(r#"{"type":"popover_state","open":false}"#),
            Some(false)
        );
        // A malformed / missing flag is treated as "nothing open" — Esc then behaves as before.
        assert_eq!(popover(r#"{"type":"popover_state"}"#), Some(false));
    }

    #[test]
    fn glass_regions_parse_css_px_rects_and_skip_incomplete() {
        // Shape as sent by ui/index.html: fractional CSS px, a pill radius of 999 (clamped
        // later by the glass layer), a negative x for an element partly off the left edge,
        // and one entry missing "h" that must be dropped.
        let msg = r#"{"type":"glass_regions","rects":[{"x":12.5,"y":10,"w":218.25,"h":36,"r":18},{"x":-4,"y":56,"w":304,"h":480,"r":20},{"x":5,"y":5,"w":10}]}"#;
        match parse_ui_action(msg) {
            Some(UiAction::GlassRegions(rects)) => {
                assert_eq!(rects.len(), 2);
                assert_eq!(
                    rects[0],
                    GlassRect {
                        x: 12.5,
                        y: 10.0,
                        w: 218.25,
                        h: 36.0,
                        radius: 18.0
                    }
                );
                assert_eq!(
                    rects[1],
                    GlassRect {
                        x: -4.0,
                        y: 56.0,
                        w: 304.0,
                        h: 480.0,
                        radius: 20.0
                    }
                );
            }
            other => panic!("expected GlassRegions, got {other:?}"),
        }
    }

    #[test]
    fn glass_regions_empty_list_clears_all_slots() {
        // chrome-hidden / popover closed: the UI reports an empty list so every slot is
        // reset in the same turn (no blurred ghost left behind on the canvas).
        let msg = r#"{"type":"glass_regions","rects":[]}"#;
        assert!(matches!(parse_ui_action(msg), Some(UiAction::GlassRegions(v)) if v.is_empty()));
        assert_eq!(parse_glass_rects(r#"{"type":"glass_regions"}"#).len(), 0);
        assert_eq!(
            parse_glass_rects(r#"{"type":"glass_regions","rects":[{"x":1}"#).len(),
            0
        );
    }

    #[test]
    fn set_opacity_clamps_blur_radius_to_slider_range() {
        let parse = |blur: i32| {
            let msg = format!(
                r#"{{"type":"set_opacity","window_opacity":0.62,"pill_opacity":0.8,"blur_radius":{blur}}}"#
            );
            match parse_ui_action(&msg) {
                Some(UiAction::SetOpacity {
                    window_opacity,
                    pill_opacity,
                    blur_radius,
                }) => {
                    assert!((window_opacity - 0.62).abs() < 1e-6);
                    assert!((pill_opacity - 0.8).abs() < 1e-6);
                    blur_radius
                }
                other => panic!("expected SetOpacity, got {other:?}"),
            }
        };
        // The slider covers 8..=36 px; out-of-range values clamp to the ends.
        assert_eq!(parse(8), 8);
        assert_eq!(parse(22), 22);
        assert_eq!(parse(28), 28);
        assert_eq!(parse(36), 36);
        assert_eq!(parse(2), 8);
        assert_eq!(parse(99), 36);
    }

    // -------------------------------------------------------------------------------------
    // P1-2: WebView2 Runtime missing / environment failure guidance
    // -------------------------------------------------------------------------------------

    #[test]
    fn webview2_failure_hresults_are_classified() {
        // The loader's "no runtime installed" codes → RuntimeMissing.
        assert_eq!(
            classify_webview2_failure(0x80070002u32 as i32),
            WebView2Failure::RuntimeMissing
        );
        assert_eq!(
            classify_webview2_failure(0x80070003u32 as i32),
            WebView2Failure::RuntimeMissing
        );
        assert_eq!(
            classify_webview2_failure(0x80070490u32 as i32),
            WebView2Failure::RuntimeMissing
        );
        // Anything else is an environment failure that keeps its HRESULT for the message.
        assert_eq!(
            classify_webview2_failure(0x80070005u32 as i32),
            WebView2Failure::EnvironmentFailed(0x80070005u32 as i32)
        );
        assert_eq!(
            classify_webview2_failure(E_FAIL.0),
            WebView2Failure::EnvironmentFailed(E_FAIL.0)
        );
    }

    #[test]
    fn webview2_guidance_body_names_problem_and_both_actions() {
        let missing = webview2_guidance_body(WebView2Failure::RuntimeMissing);
        assert!(missing.contains("缺少 Microsoft Edge WebView2 运行时，悬浮工具栏无法加载"));
        assert!(missing.contains("前往官方下载"));
        assert!(missing.contains("仅基础看图"));
        assert!(missing.contains("微软官方下载页"));

        let failed =
            webview2_guidance_body(WebView2Failure::EnvironmentFailed(0x80070005u32 as i32));
        assert!(failed.contains("初始化失败"));
        assert!(failed.contains("0x80070005"));
        assert!(failed.contains("悬浮工具栏无法加载"));
        assert!(failed.contains("前往官方下载"));
        assert!(failed.contains("仅基础看图"));
        // Never claims the runtime is missing when it was actually found but failed.
        assert!(!failed.contains("缺少 Microsoft Edge WebView2 运行时"));
    }

    #[test]
    fn webview2_download_url_is_the_official_microsoft_page() {
        assert!(WEBVIEW2_DOWNLOAD_URL
            .starts_with("https://developer.microsoft.com/microsoft-edge/webview2"));
        assert!(!WEBVIEW2_DOWNLOAD_URL.contains(' '));
        assert!(WEBVIEW2_GUIDANCE_TITLE.contains("WebView2"));
    }

    #[test]
    fn webview2_guidance_choice_maps_messagebox_buttons() {
        // IDYES (「是」) → open the download page; No / Cancel / close → basics only.
        assert_eq!(
            WebView2GuidanceChoice::from_message_box_result(IDYES.0),
            WebView2GuidanceChoice::OpenDownload
        );
        assert_eq!(
            WebView2GuidanceChoice::from_message_box_result(IDNO.0),
            WebView2GuidanceChoice::BasicsOnly
        );
        assert_eq!(
            WebView2GuidanceChoice::from_message_box_result(IDCANCEL.0),
            WebView2GuidanceChoice::BasicsOnly
        );
        assert_eq!(
            WebView2GuidanceChoice::from_message_box_result(0),
            WebView2GuidanceChoice::BasicsOnly
        );
    }

    #[test]
    fn p2_2_messages_parse() {
        // Callout tool arrives through the shared set_tool path.
        assert!(matches!(
            parse_ui_action(r#"{"type":"set_tool","tool":"callout"}"#),
            Some(UiAction::SetTool(ToolKind::Callout))
        ));
        // Independent font size: default 24, clamped to the 20..=72 stepper range.
        let font = |msg: &str| match parse_ui_action(msg) {
            Some(UiAction::SetFontSize(v)) => v,
            other => panic!("expected SetFontSize, got {other:?}"),
        };
        assert_eq!(font(r#"{"type":"set_font_size","size":24}"#), 24.0);
        assert_eq!(font(r#"{"type":"set_font_size","size":72}"#), 72.0);
        assert_eq!(font(r#"{"type":"set_font_size","size":999}"#), 72.0);
        assert_eq!(font(r#"{"type":"set_font_size","size":4}"#), 20.0);
        assert_eq!(font(r#"{"type":"set_font_size"}"#), 24.0);
        // Callout badge size presets: clamped to a sane 12..=64 px radius.
        let badge = |msg: &str| match parse_ui_action(msg) {
            Some(UiAction::SetCalloutSize(v)) => v,
            other => panic!("expected SetCalloutSize, got {other:?}"),
        };
        assert_eq!(badge(r#"{"type":"set_callout_size","radius":20}"#), 20.0);
        assert_eq!(badge(r#"{"type":"set_callout_size","radius":38}"#), 38.0);
        assert_eq!(badge(r#"{"type":"set_callout_size","radius":500}"#), 64.0);
        assert_eq!(badge(r#"{"type":"set_callout_size","radius":1}"#), 12.0);
        assert_eq!(badge(r#"{"type":"set_callout_size"}"#), 28.0);
        // Custom color picker: arbitrary 24-bit RGB, high bits masked off.
        assert!(matches!(
            parse_ui_action(r#"{"type":"set_color","rgb":11259375}"#),
            Some(UiAction::SetColor(0xABCDEF))
        ));
        assert!(matches!(
            parse_ui_action(r#"{"type":"set_color","rgb":4294967295}"#),
            Some(UiAction::SetColor(0x00FFFFFF))
        ));
    }

    #[test]
    fn p3_1_messages_parse() {
        // P3-1: pixel grid switch (settings toggle / context menu / G key).
        assert!(matches!(
            parse_ui_action(r#"{"type":"set_pixel_grid","value":false}"#),
            Some(UiAction::SetPixelGrid(false))
        ));
        assert!(matches!(
            parse_ui_action(r#"{"type":"set_pixel_grid","value":true}"#),
            Some(UiAction::SetPixelGrid(true))
        ));
        // Missing value defaults to on (the config default).
        assert!(matches!(
            parse_ui_action(r#"{"type":"set_pixel_grid"}"#),
            Some(UiAction::SetPixelGrid(true))
        ));
        // P3-1: eyedropper toggle (K key / context menu item).
        assert!(matches!(
            parse_ui_action(r#"{"type":"toggle_eyedropper"}"#),
            Some(UiAction::ToggleEyedropper)
        ));
        // Unknown types still never parse into an action.
        assert!(parse_ui_action(r#"{"type":"set_pixel_grid_x"}"#).is_none());
    }

    #[test]
    fn p3_2_messages_parse() {
        // Folder sort key: the three modes parse; anything else falls back to natural name.
        assert!(matches!(
            parse_ui_action(r#"{"type":"set_sort_mode","mode":"name"}"#),
            Some(UiAction::SetSortMode(SortMode::Name))
        ));
        assert!(matches!(
            parse_ui_action(r#"{"type":"set_sort_mode","mode":"modified"}"#),
            Some(UiAction::SetSortMode(SortMode::Modified))
        ));
        assert!(matches!(
            parse_ui_action(r#"{"type":"set_sort_mode","mode":"size"}"#),
            Some(UiAction::SetSortMode(SortMode::Size))
        ));
        assert!(matches!(
            parse_ui_action(r#"{"type":"set_sort_mode","mode":"weird"}"#),
            Some(UiAction::SetSortMode(SortMode::Name))
        ));
        // Sort direction: explicit false/true, missing defaults to ascending.
        assert!(matches!(
            parse_ui_action(r#"{"type":"set_sort_ascending","value":false}"#),
            Some(UiAction::SetSortAscending(false))
        ));
        assert!(matches!(
            parse_ui_action(r#"{"type":"set_sort_ascending","value":true}"#),
            Some(UiAction::SetSortAscending(true))
        ));
        assert!(matches!(
            parse_ui_action(r#"{"type":"set_sort_ascending"}"#),
            Some(UiAction::SetSortAscending(true))
        ));
        // Slideshow interval step (the window snaps it to 2 s / 3 s / 5 s).
        assert!(matches!(
            parse_ui_action(r#"{"type":"set_slideshow_interval","ms":5000}"#),
            Some(UiAction::SetSlideshowInterval(5000))
        ));
        assert!(matches!(
            parse_ui_action(r#"{"type":"set_slideshow_interval"}"#),
            Some(UiAction::SetSlideshowInterval(3000))
        ));
        // Fullscreen / slideshow toggles and pause/stop.
        assert!(matches!(
            parse_ui_action(r#"{"type":"toggle_fullscreen"}"#),
            Some(UiAction::ToggleFullscreen)
        ));
        assert!(matches!(
            parse_ui_action(r#"{"type":"toggle_slideshow"}"#),
            Some(UiAction::ToggleSlideshow)
        ));
        assert!(matches!(
            parse_ui_action(r#"{"type":"toggle_slideshow_pause"}"#),
            Some(UiAction::ToggleSlideshowPause)
        ));
        assert!(matches!(
            parse_ui_action(r#"{"type":"stop_slideshow"}"#),
            Some(UiAction::StopSlideshow)
        ));
        assert!(parse_ui_action(r#"{"type":"toggle_fullscreen_x"}"#).is_none());
    }
    #[test]
    fn p3_3_messages_parse() {
        use crate::app::compare::CompareMode;
        // Compare-with-next / pick: layout defaults to split-wipe, "side" selects side-by-side.
        assert!(matches!(
            parse_ui_action(r#"{"type":"compare_next","mode":"split"}"#),
            Some(UiAction::CompareNext(CompareMode::Split))
        ));
        assert!(matches!(
            parse_ui_action(r#"{"type":"compare_next","mode":"side"}"#),
            Some(UiAction::CompareNext(CompareMode::SideBySide))
        ));
        assert!(matches!(
            parse_ui_action(r#"{"type":"compare_next"}"#),
            Some(UiAction::CompareNext(CompareMode::Split))
        ));
        assert!(matches!(
            parse_ui_action(r#"{"type":"compare_pick","mode":"side"}"#),
            Some(UiAction::ComparePick(CompareMode::SideBySide))
        ));
        assert!(matches!(
            parse_ui_action(r#"{"type":"set_compare_mode","mode":"split"}"#),
            Some(UiAction::SetCompareMode(CompareMode::Split))
        ));
        assert!(matches!(
            parse_ui_action(r#"{"type":"swap_compare"}"#),
            Some(UiAction::SwapCompare)
        ));
        assert!(matches!(
            parse_ui_action(r#"{"type":"exit_compare"}"#),
            Some(UiAction::ExitCompare)
        ));
        assert!(matches!(
            parse_ui_action(r#"{"type":"toggle_compare"}"#),
            Some(UiAction::ToggleCompare)
        ));
        assert!(matches!(
            parse_ui_action(r#"{"type":"print"}"#),
            Some(UiAction::Print)
        ));
        assert!(matches!(
            parse_ui_action(r#"{"type":"set_update_channel","channel":"beta"}"#),
            Some(UiAction::SetUpdateChannel(UpdateChannel::Beta))
        ));
        assert!(matches!(
            parse_ui_action(r#"{"type":"set_show_notes_after_update","value":false}"#),
            Some(UiAction::SetShowNotesAfterUpdate(false))
        ));
        assert!(matches!(
            parse_ui_action(r#"{"type":"dismiss_update_version","version":"0.4.0"}"#),
            Some(UiAction::DismissUpdateVersion(v)) if v == "0.4.0"
        ));
        assert!(matches!(
            parse_ui_action(r#"{"type":"open_current_release_notes"}"#),
            Some(UiAction::OpenCurrentReleaseNotes)
        ));
        assert!(matches!(
            parse_ui_action(r#"{"type":"complete_onboarding"}"#),
            Some(UiAction::CompleteOnboarding)
        ));
        assert!(matches!(
            parse_ui_action(r#"{"type":"reopen_onboarding"}"#),
            Some(UiAction::ReopenOnboarding)
        ));
        assert!(matches!(
            parse_ui_action(r#"{"type":"refresh_default_apps"}"#),
            Some(UiAction::RefreshDefaultApps)
        ));
        assert!(matches!(
            parse_ui_action(r#"{"type":"open_data_dir"}"#),
            Some(UiAction::OpenDataDir)
        ));
        assert!(parse_ui_action(r#"{"type":"print_preview"}"#).is_none());
    }
}
