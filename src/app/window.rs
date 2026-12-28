use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::Instant;

use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_DOWN, COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_UP,
    COREWEBVIEW2_MOUSE_EVENT_KIND_MOVE, COREWEBVIEW2_MOUSE_EVENT_KIND_RIGHT_BUTTON_DOWN,
    COREWEBVIEW2_MOUSE_EVENT_KIND_RIGHT_BUTTON_UP, COREWEBVIEW2_MOUSE_EVENT_KIND_WHEEL,
    COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS, COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_LEFT_BUTTON,
    COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_NONE,
};
use windows::core::{implement, s, w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, POINTL, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWA_SYSTEMBACKDROP_TYPE,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Com::{
    CoCreateInstance, IDataObject, CLSCTX_INPROC_SERVER, DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Ole::{
    IDropTarget, IDropTarget_Impl, OleInitialize, OleUninitialize, RegisterDragDrop,
    ReleaseStgMedium, RevokeDragDrop, CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE,
};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, GetDpiForWindow, GetSystemMetricsForDpi, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_BACK, VK_CONTROL, VK_DELETE, VK_ESCAPE,
    VK_F11, VK_F5, VK_LEFT, VK_OEM_COMMA, VK_OEM_MINUS, VK_OEM_PLUS, VK_RIGHT, VK_SHIFT, VK_SPACE,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    DragAcceptFiles, DragFinish, FileOpenDialog, FileSaveDialog, IFileOpenDialog, IFileSaveDialog,
    ShellExecuteW, HDROP, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetCursorPos,
    GetMessageW, GetWindowLongPtrW, GetWindowPlacement, GetWindowRect, IsIconic, IsZoomed,
    KillTimer, LoadCursorW, LoadIconW, PostMessageW, PostQuitMessage, RegisterClassExW,
    SendMessageW, SetCursor, SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, TranslateMessage, CREATESTRUCTW, CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA,
    GWL_STYLE, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTLEFT, HTRIGHT, HTTOP,
    HTTOPLEFT, HTTOPRIGHT, HWND_NOTOPMOST, HWND_TOP, HWND_TOPMOST, IDC_ARROW, IDC_CROSS, IDC_HAND,
    IDC_IBEAM, IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE, MSG,
    NCCALCSIZE_PARAMS, SIZE_MAXIMIZED, SIZE_RESTORED, SM_CXFRAME, SM_CXPADDEDBORDER, SM_CYFRAME,
    SWP_FRAMECHANGED, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE,
    SW_SHOW, WINDOWPLACEMENT, WM_APP, WM_CLOSE, WM_DESTROY, WM_DPICHANGED, WM_DROPFILES,
    WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_NCCALCSIZE, WM_NCCREATE, WM_NCHITTEST, WM_NCLBUTTONDOWN, WM_RBUTTONDOWN, WM_RBUTTONUP,
    WM_SETCURSOR, WM_SETTINGCHANGE, WM_SIZE, WM_TIMER, WNDCLASSEXW, WS_EX_ACCEPTFILES,
    WS_EX_NOREDIRECTIONBITMAP, WS_MAXIMIZE, WS_MAXIMIZEBOX, WS_MINIMIZE, WS_MINIMIZEBOX, WS_POPUP,
    WS_THICKFRAME,
};

use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};

use crate::app::compare::{self, CompareMode, CompareSpec};
use crate::app::config::{
    snap_slideshow_interval, AppConfig, BgPlate, ThemeMode, UpdateChannel, JPEG_QUALITY_MAX,
    JPEG_QUALITY_MIN, SLIDESHOW_INTERVAL_DEFAULT,
};
use crate::app::default_apps;
use crate::app::eyedropper;
use crate::app::folder_nav::{self, FolderNav, SortMode, SortSpec};
use crate::app::preload::{PreloadCache, MAX_SINGLE_BYTES};
use crate::app::single_instance;
use crate::app::update_flow::{self, UpdateEvent, UpdateJob, VerifiedUpdateInfo};
use crate::app::workers::TaskScheduler;
use crate::decode::exif::{self, ImageExif};
use crate::decode::thumbs;
use crate::decode::{self, DecodeError, DecodedAsset, DecodedFrame, StaticRasterRisk};
use crate::editor::document::{
    snap_font_size, AnnotationDocument, AnnotationItem, AnnotationKind, CropAspect, EditorMode,
    HandleKind, PointF, RectF, StrokeVariant, ToolKind, ToolStyle, CALLOUT_SIZE_PRESETS,
};
use crate::io::clipboard::{self, ClipboardError, ClipboardImage, CLIPBOARD_IMAGE_NAME};
use crate::io::export;
use crate::io::print::{self, PrintOutcome};
use crate::io::recycle;
use crate::io::stitch::{
    self, EdgeStitchPlan, StitchBackground, StitchDirection, StitchEdge, StitchOptions,
    StitchSource,
};
use crate::render::annotations::text_pad;
use crate::render::device::{
    DeviceLossKind, LongPressRingRender, PasteOverlayRender, Renderer, ViewTransform,
};
use crate::render::glass::{scale_glass_rects_css, GlassRect};
use crate::updater::manifest::is_newer_version;
use crate::updater::{self, APP_VERSION};
use crate::webview::host::{escape_js_string, UiAction, WebViewHost};

const WM_APP_DECODE_DONE: u32 = WM_APP + 1;
const WM_APP_FOLDER_SCANNED: u32 = WM_APP + 2;
const WM_APP_MOUNT_WEBVIEW: u32 = WM_APP + 3;
const WM_APP_PRELOAD_DONE: u32 = WM_APP + 4;
const WM_APP_SVG_RERASTER_DONE: u32 = WM_APP + 5;
const WM_APP_EXTERNAL_OPEN: u32 = WM_APP + 6;
const WM_APP_UPDATE_EVENT: u32 = WM_APP + 7;
const WM_APP_GRACEFUL_SHUTDOWN: u32 = WM_APP + 8;
/// Posted by the OLE drop target: WPARAM(1) = files hover the window, WPARAM(0) = hover ended.
const WM_APP_DRAG_OVER: u32 = WM_APP + 9;
/// P2-1: a filmstrip thumbnail finished decoding on a worker thread (see `thumb_rx`).
const WM_APP_THUMBS_DONE: u32 = WM_APP + 11;
/// P3-3: picture B of the dual-image compare finished decoding on a worker thread.
const WM_APP_COMPARE_DONE: u32 = WM_APP + 12;
/// Multi-file drop: LPARAM = boxed `Vec<PathBuf>` for the new multi-image stitch flow.
const WM_APP_DROP_PATHS: u32 = WM_APP + 14;
/// Background stitch composition finished (see `stitch_rx`).
const WM_APP_STITCH_DONE: u32 = WM_APP + 15;
/// Clipboard/file-list stitch append finished on a worker thread.
const WM_APP_STITCH_ADDED: u32 = WM_APP + 16;
/// Interactive floating paste edge-stitch pixel composition finished on a worker thread.
const WM_APP_PASTE_STITCH_DONE: u32 = WM_APP + 17;

const ANIM_TIMER_ID: usize = 1001;
const SVG_DEBOUNCE_TIMER_ID: usize = 1002;
const UPDATE_DELAY_TIMER_ID: usize = 1003;
const UPDATE_STARTUP_DELAY_MS: u32 = 60_000;
const UPDATE_DAILY_INTERVAL_MS: u32 = 24 * 60 * 60 * 1000;
const UPDATE_RETRY_INTERVAL_MS: u32 = 6 * 60 * 60 * 1000;
/// P1-2: retries building a renderer after a device loss when even the WARP rebuild failed
/// (e.g. the graphics stack is mid-restart). Fires every 800 ms until a renderer is back.
const RENDER_RETRY_TIMER_ID: usize = 1004;
const RENDER_RETRY_INTERVAL_MS: u32 = 800;
/// P3-1: one-shot timer armed when a file decode starts on a worker thread. When it fires
/// and the decode is STILL running, the "正在解码…" shimmer pill is shown; a decode that
/// finishes earlier kills the timer, so small pictures never flash a loading state.
const LOAD_HINT_TIMER_ID: usize = 1005;
/// P3-1: how long a decode must still be running before the loading pill appears.
const LOAD_HINT_DELAY_MS: u64 = 120;
/// P3-2: one-shot slideshow auto-advance timer (re-armed after every advance / manual step).
const SLIDESHOW_TIMER_ID: usize = 1006;
/// Poll the Settings associations only after the user returns from the OS page.
const DEFAULT_APPS_RECHECK_TIMER_ID: usize = 1007;
const DEFAULT_APPS_RECHECK_INTERVAL_MS: u32 = 900;
const DEFAULT_APPS_AWAIT_MAX_MS: u64 = 120_000;
/// 60fps animation timer for interactive floating paste drag-to-stitch & camera framing.
const PASTE_ANIM_TIMER_ID: usize = 1008;
const PASTE_ANIM_INTERVAL_MS: u32 = 16;
/// Delay before showing the circular long-press ring (keeps normal clicks invisible).
const LONG_PRESS_RING_DELAY_MS: f32 = 100.0;
/// Hold duration to detach a stitched tile into interactive re-stitch drag mode.
const LONG_PRESS_DETACH_MS: f32 = 380.0;
/// Pointer movement tolerance (device px) during a long-press hold before falling back to pan/drag.
const LONG_PRESS_MOVE_SLOP_PX: f32 = 6.0;
/// P2-1: filmstrip thumbnail LRU capacity (keyed by file path).
const MAX_THUMB_CACHE: usize = 120;
/// P2-1: upper bound on the thumbnails a single `filmstrip_thumbs` request may decode.
const MAX_THUMB_BATCH: usize = 24;

/// P3-1: monotonically increasing load sequence shared by the UI thread (issuer) and the
/// decode worker threads (stampers).
///
/// Every asynchronous open — `request_open_path`'s worker decode, the startup decode — is
/// stamped with the sequence number it was issued under. A result is applied only when its
/// stamp still equals the latest number issued; `bump()` invalidates every in-flight decode
/// at once (clipboard paste, welcome screen). So clicking through pictures faster than they
/// decode can never let a slow earlier decode overwrite the picture the user switched to,
/// and a stale failure can never clear a newer image.
#[derive(Clone, Default)]
struct LoadSeq {
    next: Arc<AtomicU64>,
}

impl LoadSeq {
    /// Starts a new load: advances the sequence and returns its number (1-based).
    fn issue(&self) -> u64 {
        self.next.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// The latest issued sequence number.
    fn current(&self) -> u64 {
        self.next.load(Ordering::SeqCst)
    }

    /// True when a result stamped `seq` is still the load the UI is waiting for.
    fn is_current(&self, seq: u64) -> bool {
        seq == self.current()
    }

    /// Invalidates every in-flight load without starting a new one.
    fn bump(&self) {
        self.next.fetch_add(1, Ordering::SeqCst);
    }
}

/// P3-1: what the loading-hint timer should do when it fires.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HintTick {
    /// Nothing to show (no pending load, or the pill is already up).
    Idle,
    /// The decode is still pending and the 120 ms delay has elapsed → show the pill.
    Show,
    /// Timer woke a little early: re-arm for this many milliseconds.
    ReArm(u32),
}

/// P3-1: state machine behind the "正在解码…" shimmer pill.
///
/// `begin(seq, now)` records a new pending decode; the host arms a one-shot timer for
/// `LOAD_HINT_DELAY_MS`. `on_timer(now)` shows the pill only if that same load is still
/// pending and the full delay really elapsed (re-arming otherwise). `finish(seq)` / `cancel()`
/// clear the pending load and report whether the pill was visible (so the caller can hide
/// it right away). A stale `finish` for an older sequence is ignored — a superseded decode
/// finishing late never hides the pill of the load the user is actually waiting for.
#[derive(Default)]
struct LoadingHint {
    pending_seq: Option<u64>,
    pending_since_ms: u64,
    visible: bool,
}

impl LoadingHint {
    fn begin(&mut self, seq: u64, now_ms: u64) {
        self.pending_seq = Some(seq);
        self.pending_since_ms = now_ms;
        self.visible = false;
    }

    fn on_timer(&mut self, now_ms: u64) -> HintTick {
        if self.pending_seq.is_none() || self.visible {
            return HintTick::Idle;
        }
        let elapsed = now_ms.saturating_sub(self.pending_since_ms);
        if elapsed >= LOAD_HINT_DELAY_MS {
            self.visible = true;
            HintTick::Show
        } else {
            HintTick::ReArm((LOAD_HINT_DELAY_MS - elapsed).max(1) as u32)
        }
    }

    /// The load `seq` finished (Ok or Err). Returns true when this hid a visible pill.
    fn finish(&mut self, seq: u64) -> bool {
        if self.pending_seq != Some(seq) {
            return false;
        }
        let was_visible = self.visible;
        self.pending_seq = None;
        self.visible = false;
        was_visible
    }

    /// Abandons whatever was pending (clipboard paste / welcome screen). Returns true when
    /// a visible pill was hidden.
    fn cancel(&mut self) -> bool {
        let was_visible = self.visible;
        self.pending_seq = None;
        self.visible = false;
        was_visible
    }

    fn is_visible(&self) -> bool {
        self.visible
    }
}

struct DecodeResultMsg {
    gen_id: u64,
    path: PathBuf,
    result: Result<DecodedAsset, DecodeError>,
}

struct PreloadResultMsg {
    /// Epoch of the `PreloadCache` the job was planned under (stale results are dropped).
    epoch: u64,
    path: PathBuf,
    /// `None` = the background decode failed or produced an oversize asset; the path is
    /// only released from the pending set.
    asset: Option<DecodedAsset>,
}

struct SvgRerasterMsg {
    gen_id: u64,
    scale: f32,
    frame: DecodedFrame,
}

/// P2-1: one filmstrip thumbnail produced on a worker thread. `token` is the folder the
/// request belonged to — a result that arrives after the user navigated elsewhere is
/// dropped instead of painting a foreign thumbnail into the strip.
struct ThumbResultMsg {
    token: String,
    index: usize,
    path: PathBuf,
    uri: Option<String>,
}

/// A folder scan tagged with the request that issued it. Older scans may finish after a
/// newer navigation and must never overwrite the active folder list.
struct FolderScanResult {
    seq: u64,
    path: PathBuf,
    nav: FolderNav,
}

/// OLE drop target for file drags.
///
/// WebView2 runs in visual (composition) hosting here, so it never receives OS drag
/// messages itself and `WM_DROPFILES` only fires at drop time. Registering this target
/// gives us DragEnter / DragLeave as well, which drives the dashed "松开以打开图片"
/// overlay in `ui/index.html` via `__glassview_set_drag_over`.
#[implement(IDropTarget)]
struct FileDropTarget {
    hwnd: HWND,
}

fn hdrop_format() -> FORMATETC {
    FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    }
}

fn data_object_has_files(data: &IDataObject) -> bool {
    unsafe { data.QueryGetData(&hdrop_format()).is_ok() }
}

fn extract_dropped_paths(data: &IDataObject) -> Vec<PathBuf> {
    unsafe {
        let Ok(mut medium) = data.GetData(&hdrop_format()) else {
            return Vec::new();
        };
        let hdrop = HDROP(medium.u.hGlobal.0);
        let out = clipboard::hdrop_paths(hdrop);
        ReleaseStgMedium(&mut medium);
        out
    }
}

impl IDropTarget_Impl for FileDropTarget_Impl {
    fn DragEnter(
        &self,
        pdataobj: Option<&IDataObject>,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        _pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        let ok = pdataobj.map(data_object_has_files).unwrap_or(false);
        unsafe {
            *pdweffect = if ok { DROPEFFECT_COPY } else { DROPEFFECT_NONE };
            if ok {
                let _ = PostMessageW(self.hwnd, WM_APP_DRAG_OVER, WPARAM(1), LPARAM(0));
            }
        }
        Ok(())
    }

    fn DragOver(
        &self,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        _pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        unsafe {
            *pdweffect = DROPEFFECT_COPY;
        }
        Ok(())
    }

    fn DragLeave(&self) -> windows::core::Result<()> {
        unsafe {
            let _ = PostMessageW(self.hwnd, WM_APP_DRAG_OVER, WPARAM(0), LPARAM(0));
        }
        Ok(())
    }

    fn Drop(
        &self,
        pdataobj: Option<&IDataObject>,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        _pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        unsafe {
            *pdweffect = DROPEFFECT_COPY;
            let _ = PostMessageW(self.hwnd, WM_APP_DRAG_OVER, WPARAM(0), LPARAM(0));
        }
        if let Some(obj) = pdataobj {
            let paths = extract_dropped_paths(obj);
            if !paths.is_empty() {
                let raw = Box::into_raw(Box::new(paths));
                unsafe {
                    let _ = PostMessageW(
                        self.hwnd,
                        WM_APP_DROP_PATHS,
                        WPARAM(0),
                        LPARAM(raw as isize),
                    );
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CropHandle {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Top,
    Bottom,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CanvasCursor {
    Arrow,
    Hand,
    Move,
    Cross,
    IBeam,
    SizeNWSE,
    SizeNESW,
    SizeNS,
    SizeWE,
}

#[derive(Clone, Debug)]
enum CanvasDrag {
    None,
    Pan,
    /// Dragging the interactive floating pasted image to stitch onto one of the 4 edges.
    PasteDrag {
        grab_offset: PointF,
    },
    /// Long-pressing a tile on a stitched canvas to lift and re-stitch it.
    StitchHold {
        tile_index: usize,
        start_screen: (i32, i32),
        started_at: Instant,
    },
    DrawNew {
        start: PointF,
    },
    MoveItem {
        id: u64,
        last: PointF,
    },
    DragHandle {
        id: u64,
        handle: HandleKind,
    },
    CropMove {
        last: PointF,
    },
    CropResize {
        handle: CropHandle,
    },
    CropNew {
        start: PointF,
    },
    /// P3-3: dragging the split-wipe divider handle (View mode compare).
    CompareSplit,
}

#[derive(Clone)]
enum PendingNav {
    Close,
    OpenPath {
        path: PathBuf,
        scan_folder: bool,
        /// Set when the navigation came from a folder-index jump: the cursor moves only
        /// after an unsaved-changes prompt is accepted, so cancelling never changes index.
        folder_index: Option<usize>,
    },
    StepFolder(isize),
    ApplyUpdate(PathBuf),
    /// P1-1: image (or file list) read from the clipboard by Ctrl+V.
    PasteClipboard(Box<ClipboardImage>),
}

/// P3-2: plain window rectangle (screen pixels) captured before entering fullscreen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WindowBox {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl WindowBox {
    fn from_rect(r: RECT) -> Self {
        Self {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        }
    }

    fn width(self) -> i32 {
        self.right - self.left
    }

    fn height(self) -> i32 {
        self.bottom - self.top
    }
}

/// P3-2: everything needed to put the window back exactly as it was before `F11`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FullscreenSaved {
    rect: WindowBox,
    maximized: bool,
    style: u32,
}

/// P3-2: how to leave fullscreen — a window that was maximized returns maximized (the OS
/// recomputes the same maximized rect); a restored window returns to its exact rectangle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RestorePlan {
    Maximized,
    RestoreTo(WindowBox),
}

fn fullscreen_restore_plan(saved: &FullscreenSaved) -> RestorePlan {
    if saved.maximized {
        RestorePlan::Maximized
    } else {
        RestorePlan::RestoreTo(saved.rect)
    }
}

/// P3-2: DWM corner preference — square in fullscreen and while maximized (content fills
/// the screen edge to edge), rounded on a restored window.
fn corner_should_round(fullscreen: bool, maximized: bool) -> bool {
    !fullscreen && !maximized
}

/// P3-2: slideshow state machine. `interval_ms` is the auto-advance step (2 s / 3 s /
/// 5 s); `paused` is sticky — opening a popover / switching to Annotate auto-pauses and
/// only `Space` (or restarting with F5) resumes. Pure, so the transitions are unit tested
/// without a window or a real timer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Slideshow {
    active: bool,
    paused: bool,
    interval_ms: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SlideshowTick {
    /// Not running, or paused: nothing to do.
    Idle,
    /// Move to the next picture.
    Advance,
    /// The stage was blocked (popover open, editing mode…): the slideshow paused itself.
    AutoPaused,
}

impl Slideshow {
    fn stopped() -> Self {
        Self {
            active: false,
            paused: false,
            interval_ms: SLIDESHOW_INTERVAL_DEFAULT,
        }
    }

    fn start(&mut self, interval_ms: u32) {
        self.active = true;
        self.paused = false;
        self.interval_ms = interval_ms;
    }

    fn stop(&mut self) {
        self.active = false;
        self.paused = false;
    }

    /// Returns `true` when the state actually changed (was playing → now paused).
    fn pause(&mut self) -> bool {
        if self.active && !self.paused {
            self.paused = true;
            true
        } else {
            false
        }
    }

    /// Returns `true` when the state actually changed (was paused → now playing).
    fn resume(&mut self) -> bool {
        if self.active && self.paused {
            self.paused = false;
            true
        } else {
            false
        }
    }

    /// Space while a slideshow is running: returns `true` when it is paused afterwards
    /// (a stopped slideshow stays stopped and unpaused).
    fn toggle_pause(&mut self) -> bool {
        if self.paused {
            self.resume();
        } else {
            self.pause();
        }
        self.paused
    }

    /// Timer tick: only an active, unpaused slideshow with a clear stage advances. When
    /// the stage is blocked the slideshow pauses itself instead of skipping pictures.
    fn on_tick(&mut self, can_advance: bool) -> SlideshowTick {
        if !self.active || self.paused {
            return SlideshowTick::Idle;
        }
        if !can_advance {
            self.paused = true;
            return SlideshowTick::AutoPaused;
        }
        SlideshowTick::Advance
    }

    fn is_running(&self) -> bool {
        self.active && !self.paused
    }
}

/// P3-3: state of the dual-image compare (View mode). Picture A is the normal current
/// image (`current_asset`); picture B is a second decoded picture compared against it.
#[derive(Clone)]
struct CompareState {
    /// Path of picture B when it came from disk (`None` = a clipboard image swapped in).
    path_b: Option<PathBuf>,
    /// Display name of B for the top-right corner tag.
    name_b: String,
    /// Decoded B picture (its primary frame lives in the renderer's second slot).
    asset_b: DecodedAsset,
    mode: CompareMode,
    /// Divider fraction (split-wipe only), kept inside `compare::SPLIT_MIN..=SPLIT_MAX`.
    split: f32,
}

/// P3-3: worker → UI message carrying the decoded picture B (or its failure).
struct CompareResultMsg {
    seq: u64,
    path: Option<PathBuf>,
    name: String,
    mode: CompareMode,
    result: Result<DecodedAsset, String>,
}

struct AppState {
    hwnd: HWND,
    startup_instant: Instant,
    bench_mode: bool,
    first_frame_reported: bool,
    config: AppConfig,
    /// P1-2: `None` only while a lost GPU device is being rebuilt (see `render_now` /
    /// `rebuild_renderer`); the retry timer keeps trying until a fresh renderer is back.
    renderer: Option<Renderer>,
    /// P1-2: how many times the renderer was rebuilt after a device loss (diagnostics).
    renderer_recoveries: u32,
    /// P1-2: true while `RENDER_RETRY_TIMER_ID` is armed.
    renderer_retry_armed: bool,
    webview: Rc<RefCell<WebViewHost>>,
    view: ViewTransform,
    current_path: Option<PathBuf>,
    current_asset: Option<DecodedAsset>,
    current_frame_idx: usize,
    anim_playing: bool,
    folder_nav: FolderNav,
    /// P3-2: direction of the last folder step (+1 next / slideshow, −1 prev) — decides
    /// which neighbour the background pre-decode favours.
    nav_direction: isize,
    /// P3-2: bounded LRU of pre-decoded neighbour pictures (replaces the old map + FIFO vec).
    preload: PreloadCache,
    /// P3-2: bumped whenever the folder list order changes (scan landed, sort changed,
    /// delete, save re-sort). Part of `folder_token`, so the filmstrip rebuilds its tiles
    /// and drops thumbnails requested under the old order.
    order_epoch: u64,
    /// P3-2: snapshot of the window before entering borderless fullscreen (None = windowed).
    fullscreen: Option<FullscreenSaved>,
    /// P3-2: the window's *restored* geometry (`WINDOWPLACEMENT::rcNormalPosition`) captured
    /// on fullscreen entry. A window that was maximized is first put back at this restored
    /// rect and then maximized through the normal `ShowWindow(SW_MAXIMIZE)` path, which
    /// reproduces the exact maximized rectangle (7px invisible-border overhang) — calling
    /// SW_MAXIMIZE straight from the fullscreen rect does not.
    fullscreen_normal_rect: Option<WindowBox>,
    /// P3-2: slideshow state machine (F5 / context menu, Space pause, Esc stop).
    slideshow: Slideshow,
    /// P3-1: monotonic decode sequence (was `decode_gen`) — drops stale decode results so
    /// a slow earlier load can never overwrite the picture the user switched to.
    load_seq: LoadSeq,
    /// P3-1: "正在解码…" shimmer pill state machine (>120 ms decodes only).
    load_hint: LoadingHint,
    /// P3-1: true while the View-mode canvas colour eyedropper is armed (K / context menu).
    eyedropper: bool,
    /// P3-1: whether the floating eyedropper HUD is currently on screen (dedupes hide scripts).
    eyedropper_hud_visible: bool,
    decode_tx: Sender<DecodeResultMsg>,
    decode_rx: Receiver<DecodeResultMsg>,
    preload_tx: Sender<PreloadResultMsg>,
    preload_rx: Receiver<PreloadResultMsg>,
    svg_tx: Sender<SvgRerasterMsg>,
    svg_rx: Receiver<SvgRerasterMsg>,
    folder_tx: Sender<FolderScanResult>,
    folder_rx: Receiver<FolderScanResult>,
    /// Monotonic folder-scan request id; only the latest scan may replace `folder_nav`.
    folder_scan_seq: u64,
    external_rx: Receiver<Option<PathBuf>>,
    update_tx: Sender<UpdateEvent>,
    update_rx: Receiver<UpdateEvent>,
    /// The update job currently in flight, if any. Used to discard stale completion events.
    update_job: Option<UpdateJob>,
    available_update: Option<VerifiedUpdateInfo>,
    update_busy: bool,
    update_cancel: Arc<AtomicBool>,
    update_status_line: String,
    /// When the user just upgraded from an older version, carries the previous version so
    /// the post-update "What's New" modal pops once after `UiReady`.
    pending_post_update_from: Option<String>,
    /// Fresh install waiting to display the 3-step onboarding modal once `UiReady` fires.
    pending_onboarding: bool,
    /// True while the onboarding modal is on screen (defers automatic update checks).
    onboarding_active: bool,
    pinned: bool,
    ui_mouse_captured: bool,
    last_mouse: POINT,
    webview_mounted: bool,
    codec_missing: Option<(String, String)>,
    // Phase 3 Vector Editor State
    mode: EditorMode,
    tool: ToolKind,
    style: ToolStyle,
    doc: AnnotationDocument,
    draft_item: Option<AnnotationItem>,
    crop_draft: Option<RectF>,
    crop_aspect: CropAspect,
    canvas_drag: CanvasDrag,
    pending_text_pos: Option<PointF>,
    ime_active: bool,
    pending_nav: Option<PendingNav>,
    /// M1b-4: latest glass surface rects reported by the UI, in CSS pixels. Kept so a DPI
    /// change (WM_DPICHANGED) can re-scale them without waiting for the WebView to re-report.
    glass_regions_css: Vec<GlassRect>,
    /// The same rects converted to physical client pixels and last pushed to the renderer;
    /// used to skip redundant renders when a UI update reports an unchanged layout.
    glass_rects_phys: Vec<GlassRect>,
    /// Kept alive for the window's lifetime: the registered OLE drop target (file drag hover).
    drop_target: Option<IDropTarget>,
    /// P2-1: filmstrip thumbnails already decoded, keyed by path (`data:image/png;base64,…`),
    /// plus the LRU order used to evict past `MAX_THUMB_CACHE` entries.
    thumb_cache: HashMap<PathBuf, String>,
    thumb_order: Vec<PathBuf>,
    /// Paths whose thumbnail is being decoded on a worker thread right now.
    thumb_pending: HashMap<PathBuf, ()>,
    thumb_tx: Sender<ThumbResultMsg>,
    thumb_rx: Receiver<ThumbResultMsg>,
    /// P2-1: true while the canvas context menu is on screen, so Esc / wheel / a click
    /// dismiss the menu instead of reaching the app's own Esc (close window) shortcut.
    context_menu_open: bool,
    /// P2-5: mirrored from the WebView (`popover_state`): true while a dismissible popover
    /// is on screen — EXIF info overlay, settings panel, update card, custom color picker
    /// or the canvas context menu. The native Esc handler closes that popover through the
    /// UI and returns, so `I` / `Ctrl+,` followed by Esc never closes the whole window.
    popover_open: bool,
    /// P3-4 fix: true while a blocking native Win32 dialog (open / save / print) is on
    /// screen. The dialog's own modal loop still dispatches WM_TIMER, so this flag keeps
    /// `slideshow_stage_clear` false and the slideshow never pages behind the dialog.
    native_modal_open: bool,
    /// P2-1: file waiting for the glass "移入回收站" confirmation dialog (None = no dialog).
    /// The path is pinned so the confirm always recycles exactly the file the dialog named.
    pending_recycle: Option<PathBuf>,
    /// P2-3: static-rasterization risk dialog waiting for an answer (animated GIF / animated
    /// WebP / SVG save). While set the dialog is modal: only `StaticSaveChoice` gets through.
    pending_static_save: Option<StaticRasterRisk>,
    /// P2-3: navigation parked behind the unsaved-changes modal's "保存并继续". It survives
    /// the static-rasterization dialog so choosing 仍继续 / 另存为副本 there still closes or
    /// switches once the save really succeeded; a cancelled/failed save drops it.
    after_save_nav: Option<PendingNav>,
    /// P3-3: dual-image compare state (None = normal single-picture viewing).
    compare: Option<CompareState>,
    /// Unix ms until which the Default Apps URI owns foreground focus. Kept as
    /// a deadline instead of a modal wait: Settings is a separate process and
    /// often takes >2s to arrive, but the editor stays usable immediately.
    default_apps_await_until_ms: u64,
    /// Set only after Settings (or another window) has actually taken focus.
    /// This prevents an early timer tick from mistaking our own launch delay
    /// for the user returning from Windows Settings.
    default_apps_saw_other_focus: bool,
    /// P3-3: sequence of the latest picture-B decode request (stale results are dropped).
    compare_seq: u64,
    compare_tx: Sender<CompareResultMsg>,
    compare_rx: Receiver<CompareResultMsg>,
    /// Fixed-size, bounded background lanes. Decode lanes replace queued work when full;
    /// the I/O lane serialises updater network work and folder scans.
    decode_scheduler: TaskScheduler,
    preload_scheduler: TaskScheduler,
    thumb_scheduler: TaskScheduler,
    svg_scheduler: TaskScheduler,
    compare_scheduler: TaskScheduler,
    stitch_scheduler: TaskScheduler,
    stitch_add_scheduler: TaskScheduler,
    io_scheduler: TaskScheduler,
    /// Multi-image stitch dialog state (None = closed).
    stitch: Option<StitchState>,
    stitch_seq: u64,
    stitch_tx: Sender<StitchResultMsg>,
    stitch_rx: Receiver<StitchResultMsg>,
    stitch_add_tx: Sender<StitchAddMsg>,
    stitch_add_rx: Receiver<StitchAddMsg>,
    /// Interactive floating paste overlay for 4-edge drag-to-stitch.
    paste_overlay: Option<PasteOverlayState>,
    paste_stitch_seq: u64,
    paste_stitch_tx: Sender<PasteStitchResultMsg>,
    paste_stitch_rx: Receiver<PasteStitchResultMsg>,
    /// Tracks individual source tiles of the current interactively stitched canvas so any
    /// stitched piece can be detached via long-press or right-click and re-stitched.
    stitched_session: Option<StitchedSession>,
    /// Stitched tile under the pointer when the right-click context menu opened.
    context_menu_tile: Option<usize>,
}

#[derive(Clone)]
struct StitchedTile {
    rect: RectF,
    frame: Arc<DecodedFrame>,
    source_path: Option<PathBuf>,
}

#[derive(Clone)]
struct StitchedSession {
    tiles: Vec<StitchedTile>,
    background: StitchBackground,
}

impl StitchedSession {
    fn total_tile_bytes(&self) -> usize {
        self.tiles.iter().fold(0usize, |acc, t| {
            acc.saturating_add(t.frame.pixels_pbgra.len())
        })
    }
}

struct ReStitchRestore {
    canvas_asset: DecodedAsset,
    session: StitchedSession,
    doc: AnnotationDocument,
    view: ViewTransform,
}

struct PasteOverlayState {
    asset: DecodedAsset,
    source_path: Option<PathBuf>,
    x: f32,
    y: f32,
    hovered_edge: Option<StitchEdge>,
    visual_edge: Option<StitchEdge>,
    dock_alpha: f32,
    started_at: Instant,
    last_tick: Instant,
    target_camera: (f32, f32, f32),
    saved_view: ViewTransform,
    /// Present when this overlay was detached from an already-stitched image so Cancel / Esc
    /// restores the stitched canvas untouched.
    restore: Option<ReStitchRestore>,
    commit: Option<PasteCommitAnim>,
}

struct PasteCommitAnim {
    edge: StitchEdge,
    plan: EdgeStitchPlan,
    base_frame: Arc<DecodedFrame>,
    pasted_frame: Arc<DecodedFrame>,
    pasted_source_path: Option<PathBuf>,
    background: StitchBackground,
    start_pos: (f32, f32),
    target_pos: (f32, f32),
    start_camera: (f32, f32, f32),
    target_camera: (f32, f32, f32),
    started_at: Instant,
    duration_ms: f32,
    seq: u64,
    composed_frame: Option<DecodedFrame>,
    error: Option<String>,
}

struct PasteStitchResultMsg {
    seq: u64,
    result: Result<DecodedFrame, String>,
}

struct StitchState {
    sources: Vec<StitchSourceEntry>,
    options: StitchOptions,
    busy: bool,
    adding: bool,
}

struct StitchSourceEntry {
    path: PathBuf,
    width: u32,
    height: u32,
    is_animated: bool,
    /// Already-decoded clipboard frame, used when `path` is empty.
    frame: Option<Arc<DecodedFrame>>,
}

struct StitchResultMsg {
    seq: u64,
    result: Result<DecodedFrame, String>,
}

enum StitchAddSource {
    Path(PathBuf),
    Frame(Arc<DecodedFrame>),
}

struct StitchAddMsg {
    seq: u64,
    entries: Vec<StitchSourceEntry>,
    skipped: usize,
    clipboard: bool,
}

impl AppState {
    fn effective_light_theme(&self) -> bool {
        match self.config.theme_mode {
            ThemeMode::Light => true,
            ThemeMode::Dark => false,
            ThemeMode::System => is_windows_light_theme(),
        }
    }

    fn current_frame(&self) -> Option<&DecodedFrame> {
        let asset = self.current_asset.as_ref()?;
        let idx = self
            .current_frame_idx
            .min(asset.frames.len().saturating_sub(1));
        asset.frames.get(idx)
    }

    fn render_now(&mut self) {
        // P1-2: a lost GPU device (DXGI_ERROR_DEVICE_REMOVED / RESET / D2DERR_RECREATE_TARGET)
        // surfaces as `Some(kind)` from render(). The dead renderer is dropped, a fresh one is
        // built (hardware → WARP cascade), the WebView2 visual and the current image are
        // re-bound, and the frame the user asked for is drawn right away — no black window.
        // If the rebuild itself fails (graphics stack still restarting), stop here and let the
        // retry timer keep trying in the background.
        for attempt in 0..3 {
            if self.renderer.is_none() {
                self.arm_renderer_retry();
                return;
            }
            // The renderer is healthy again. Disarm the retry timer before drawing so a
            // clean frame never leaves it armed and a later transient device loss can arm
            // it again from scratch.
            self.kill_renderer_retry();
            let loss = match (&mut self.renderer, &self.current_asset) {
                (Some(renderer), Some(asset)) => {
                    let idx = self
                        .current_frame_idx
                        .min(asset.frames.len().saturating_sub(1));
                    renderer.render(
                        &mut self.view,
                        &self.doc,
                        self.mode,
                        self.draft_item.as_ref(),
                        self.crop_draft,
                        asset.frames.get(idx),
                    )
                }
                (Some(renderer), None) => renderer.render(
                    &mut self.view,
                    &self.doc,
                    self.mode,
                    self.draft_item.as_ref(),
                    self.crop_draft,
                    None,
                ),
                (None, _) => {
                    self.arm_renderer_retry();
                    return;
                }
            };
            match loss {
                None => {
                    return;
                }
                Some(kind) => {
                    if attempt == 2 || !self.rebuild_renderer(kind) {
                        self.arm_renderer_retry();
                        return;
                    }
                }
            }
        }
    }

    /// P1-2: uploads a frame to the GPU. When the upload is what noticed the dead device
    /// (CreateBitmap → D2DERR_RECREATE_TARGET / DXGI_ERROR_DEVICE_REMOVED), the renderer is
    /// rebuilt once and the upload retried on the fresh device, so the image still lands.
    fn upload_frame_recovering(&mut self, frame: &DecodedFrame) -> Result<(), String> {
        let first = match self.renderer.as_mut() {
            Some(renderer) => renderer.upload_frame(frame),
            None => return Err("renderer unavailable".to_string()),
        };
        match first {
            Ok(()) => Ok(()),
            Err(err) => {
                let loss = self
                    .renderer
                    .as_mut()
                    .and_then(|renderer| renderer.take_pending_device_loss());
                match loss {
                    Some(kind) => {
                        if !self.rebuild_renderer(kind) {
                            self.renderer = None;
                            self.arm_renderer_retry();
                            return Err(err);
                        }
                        let retry = match self.renderer.as_mut() {
                            Some(renderer) => match renderer.upload_frame(frame) {
                                Ok(()) => return Ok(()),
                                Err(retry_err) => {
                                    (retry_err, renderer.take_pending_device_loss().is_some())
                                }
                            },
                            None => (err, true),
                        };
                        if retry.1 {
                            // The fresh device died again before the retry landed: drop it so
                            // the retry timer rebuilds instead of painting through a dead target.
                            self.renderer = None;
                            self.arm_renderer_retry();
                        }
                        Err(retry.0)
                    }
                    None => Err(err),
                }
            }
        }
    }

    /// Uploads a frame that is about to become (or has just become) the current asset.
    /// If the upload fails for any reason, drop the renderer and arm the retry timer:
    /// `rebuild_renderer` will re-upload `current_frame()` once it succeeds, so the canvas
    /// catches up without leaving a stale pre-save bitmap. Callers must make sure
    /// `current_asset` holds the frame by the time the timer fires (or immediately after
    /// this returns `Err`). A failure that did not report device loss (for example a
    /// transient CreateBitmap failure) also lands here, so the retry is never skipped.
    fn sync_uploaded_frame(&mut self, frame: &DecodedFrame) -> Result<(), String> {
        match self.upload_frame_recovering(frame) {
            Ok(()) => Ok(()),
            Err(err) => {
                self.renderer = None;
                self.arm_renderer_retry();
                Err(err)
            }
        }
    }

    /// Closes the floating IME box when a new image or stitch result replaces the
    /// document it was editing. The hidden box has no cancel path of its own, so
    /// the host clears both sides of the text-entry state.
    fn cancel_ime_silently(&mut self) {
        if !self.ime_active && self.pending_text_pos.is_none() {
            return;
        }
        self.ime_active = false;
        self.pending_text_pos = None;
        self.webview.borrow_mut().exec_script(
            "var b=document.getElementById('ime-box');if(b)b.classList.add('hidden');",
        );
    }

    /// P2-3: a pending static-rasterization dialog can be up when a fresh document
    /// replaces the current image (for example a stitch result or clipboard paste).
    /// Close the glass modal and drop any continuation parked behind it so it cannot
    /// reappear over the new picture.
    fn clear_static_save_prompt(&mut self) {
        if self.pending_static_save.take().is_some() {
            self.after_save_nav = None;
            self.push_ui_state(None);
        }
    }

    /// P1-2: rebuilds the whole GPU stack after a device loss and re-binds everything that
    /// referenced the dead device: the composition tree (and with it the WebView2 overlay's
    /// visual target), the glass rects / DPI scale and the current image. The dead renderer
    /// is dropped first because DirectComposition allows a single target per HWND and the old
    /// target must be released before the new device can compose the same window.
    fn rebuild_renderer(&mut self, kind: DeviceLossKind) -> bool {
        let started = Instant::now();
        if self.renderer.is_some() {
            eprintln!(
                "[GlassView] render device lost ({}): rebuilding renderer",
                kind.label()
            );
        }
        self.renderer = None;
        let light = self.effective_light_theme();
        let rebuilt = Renderer::new(
            self.hwnd,
            light,
            self.config.window_opacity,
            self.config.blur_radius as f32,
        );
        let mut renderer = match rebuilt {
            Ok(renderer) => renderer,
            Err(err) => {
                eprintln!("[GlassView] renderer rebuild failed: {err}");
                return false;
            }
        };
        renderer.bg_plate = self.config.bg_plate;
        renderer.pixel_grid = self.config.pixel_grid;
        let dpi_scale = self.webview.borrow().dpi_scale();
        let _ = renderer.set_glass_dpi_scale(dpi_scale);
        let _ = renderer.set_glass_rects(&self.glass_rects_phys);
        if let Some(frame) = self.current_frame() {
            if let Err(err) = renderer.upload_frame(frame) {
                eprintln!("[GlassView] re-uploading the current image failed: {err}");
                if renderer.take_pending_device_loss().is_some() {
                    return false;
                }
            }
        }
        // P3-3: a compare session survives a device-loss rebuild — picture B and the layout
        // are restored onto the fresh device just like picture A.
        if let Some(c) = self.compare.clone() {
            if let Err(err) = renderer.upload_compare_frame(c.asset_b.primary_frame()) {
                eprintln!("[GlassView] re-uploading compare picture B failed: {err}");
                if renderer.take_pending_device_loss().is_some() {
                    return false;
                }
            }
            renderer.set_compare(Some(CompareSpec {
                mode: c.mode,
                split: c.split,
            }));
        }
        if let Some(ov) = self.paste_overlay.as_ref() {
            if let Err(err) = renderer.upload_paste_overlay(ov.asset.primary_frame()) {
                eprintln!("[GlassView] re-uploading floating paste image failed: {err}");
                if renderer.take_pending_device_loss().is_some() {
                    return false;
                }
            }
        }
        let backend = renderer.backend();
        let visual = renderer.webview_visual.clone();
        self.renderer = Some(renderer);
        // The WebView2 composition controller pointed at the dead device's visual tree; bind
        // it to the rebuilt tree so the toolbar keeps painting over the canvas.
        self.webview.borrow().set_root_visual(&visual);
        if !self.webview_mounted {
            // A rebuild before the overlay ever mounted: let the normal mount path run on
            // the fresh renderer instead of leaving the window without its toolbar.
            unsafe {
                let _ = PostMessageW(self.hwnd, WM_APP_MOUNT_WEBVIEW, WPARAM(0), LPARAM(0));
            }
        }
        self.renderer_recoveries = self.renderer_recoveries.saturating_add(1);
        eprintln!(
            "[GlassView] renderer rebuilt in {}ms (backend={}, recovery #{})",
            started.elapsed().as_millis(),
            backend.label(),
            self.renderer_recoveries
        );
        true
    }

    fn arm_renderer_retry(&mut self) {
        if !self.renderer_retry_armed {
            self.renderer_retry_armed = true;
            unsafe {
                let _ = SetTimer(
                    self.hwnd,
                    RENDER_RETRY_TIMER_ID,
                    RENDER_RETRY_INTERVAL_MS,
                    None,
                );
            }
        }
    }

    fn kill_renderer_retry(&mut self) {
        if self.renderer_retry_armed {
            self.renderer_retry_armed = false;
            unsafe {
                let _ = KillTimer(self.hwnd, RENDER_RETRY_TIMER_ID);
            }
        }
    }

    fn guard_dirty_or_run(&mut self, nav: PendingNav) {
        if self.doc.dirty {
            self.pending_nav = Some(nav);
            self.webview.borrow_mut().exec_script(
                "if(window.__glassview_show_unsaved)window.__glassview_show_unsaved(true);",
            );
        } else {
            self.execute_nav(nav);
        }
    }

    fn execute_nav(&mut self, nav: PendingNav) {
        match nav {
            PendingNav::Close => unsafe {
                self.doc.dirty = false;
                let _ = DestroyWindow(self.hwnd);
            },
            PendingNav::OpenPath {
                path: p,
                scan_folder: scan,
                folder_index,
            } => {
                self.close_stitch();
                self.cancel_paste_overlay(false);
                if let Some(index) = folder_index {
                    let from = self.folder_nav.index as isize;
                    let to = index as isize;
                    if to != from {
                        self.nav_direction = if to < from { -1 } else { 1 };
                    }
                    self.folder_nav.index = index;
                }
                self.doc.reset();
                self.mode = EditorMode::View;
                self.crop_draft = None;
                self.draft_item = None;
                self.request_open_path(p, scan);
            }
            PendingNav::StepFolder(delta) => {
                // P3-2: remember the step direction — the background pre-decode favours
                // the neighbour the user is heading toward (next for →, prev for ←).
                if delta != 0 {
                    self.nav_direction = delta.signum();
                }
                if let Some(p) = self.folder_nav.step(delta) {
                    self.close_stitch();
                    self.cancel_paste_overlay(false);
                    self.doc.reset();
                    self.mode = EditorMode::View;
                    self.crop_draft = None;
                    self.draft_item = None;
                    self.request_open_path(p, false);
                    // P3-2: a manual ←/→ during a slideshow gives the new picture a full
                    // interval again instead of advancing right away on the old timer.
                    self.rearm_slideshow_timer();
                }
            }
            PendingNav::ApplyUpdate(installer_path) => {
                // Ask sibling instances whether they can close safely. The probe is
                // synchronous on the UI thread, so each sibling answers on its own UI
                // thread before we signal the shutdown event.
                if !updater::apply::probe_sibling_instances(1500) {
                    self.update_busy = false;
                    self.push_update_ui(
                        false,
                        false,
                        0,
                        "",
                        Some("检测到其他窗口有未保存修改或未响应，已中止更新"),
                        false,
                    );
                    return;
                }
                match updater::apply::launch_silent_overwrite(
                    &installer_path,
                    self.current_path.as_deref(),
                ) {
                    Ok(()) => unsafe {
                        self.doc.dirty = false;
                        let _ = DestroyWindow(self.hwnd);
                    },
                    Err(e) => {
                        self.update_busy = false;
                        self.push_update_ui(false, false, 0, "", Some(&e), false);
                    }
                }
            }
            PendingNav::PasteClipboard(img) => {
                let ClipboardImage { asset, source_path } = *img;
                self.close_stitch();
                self.cancel_paste_overlay(false);
                if let Some(path) = source_path {
                    // Files copied in Explorer (CF_HDROP) open exactly like a dropped file.
                    self.doc.reset();
                    self.mode = EditorMode::View;
                    self.crop_draft = None;
                    self.draft_item = None;
                    self.request_open_path(path, true);
                } else {
                    self.apply_clipboard_image(asset);
                }
            }
        }
    }

    fn push_update_ui(
        &self,
        busy: bool,
        bg_downloading: bool,
        progress: u32,
        status_text: &str,
        toast: Option<&str>,
        open_card: bool,
    ) {
        let (
            avail,
            ver,
            notes,
            size_mb,
            releases_json,
            cached_ready,
            sig_ok,
            notes_sig_ok,
            dismissed,
        ) = match &self.available_update {
            Some(info) => {
                let m = &info.manifest;
                (
                    true,
                    m.version.as_str(),
                    m.notes.as_str(),
                    if m.size_bytes > 0 {
                        format!("{:.1}", m.size_bytes as f64 / (1024.0 * 1024.0))
                    } else {
                        String::new()
                    },
                    updater::notes::serialize_releases_json(&info.releases),
                    info.cached_installer.is_some(),
                    info.installer_signature_verified,
                    info.notes_signature_ok,
                    !self.config.dismissed_update_version.is_empty()
                        && self.config.dismissed_update_version == m.version,
                )
            }
            None => (
                false,
                "",
                "",
                String::new(),
                "[]".to_string(),
                false,
                false,
                false,
                false,
            ),
        };
        let toast_js = match toast {
            Some(t) => format!("\"{}\"", escape_js_string(t)),
            None => "null".to_string(),
        };
        let portable_mode = AppConfig::is_portable_mode();
        let script = format!(
            "if(window.__glassview_update_status){{window.__glassview_update_status({{available:{},version:\"{}\",notes:\"{}\",releases:{},size_mb:\"{}\",cached_ready:{},signature_verified:{},notes_signature_ok:{},dismissed:{},portable_mode:{},has_portable:{},busy:{},bg_downloading:{},progress:{},status_text:\"{}\",status_line:\"{}\",open_card:{},toast:{}}});}}",
            avail,
            escape_js_string(ver),
            escape_js_string(notes),
            releases_json,
            size_mb,
            cached_ready,
            sig_ok,
            notes_sig_ok,
            dismissed,
            portable_mode,
            self.available_update
                .as_ref()
                .and_then(|u| u.manifest.portable_url.as_ref())
                .is_some(),
            busy,
            bg_downloading,
            progress,
            escape_js_string(status_text),
            escape_js_string(&self.update_status_line),
            open_card,
            toast_js
        );
        self.webview.borrow_mut().exec_script(&script);
    }

    fn push_release_notes_modal(
        &self,
        mode: &str,
        from_version: Option<&str>,
        version: &str,
        releases: &[updater::notes::VersionNotes],
    ) {
        let releases_json = updater::notes::serialize_releases_json(releases);
        let script = format!(
            "if(window.__glassview_release_notes_modal){{window.__glassview_release_notes_modal({{mode:\"{}\",from_version:\"{}\",version:\"{}\",releases:{}}});}}",
            escape_js_string(mode),
            escape_js_string(from_version.unwrap_or("")),
            escape_js_string(version),
            releases_json
        );
        self.webview.borrow_mut().exec_script(&script);
    }

    fn push_default_apps_to_ui(&self) {
        let portable = AppConfig::is_portable_mode();
        let mut rows_json = String::from("[");
        if !portable {
            for (i, entry) in default_apps::read_common_associations().iter().enumerate() {
                if i > 0 {
                    rows_json.push(',');
                }
                rows_json.push_str(&format!(
                    "{{\"ext\":\"{}\",\"handler\":\"{}\",\"matched\":{}}}",
                    escape_js_string(entry.ext),
                    escape_js_string(&entry.handler),
                    entry.matched
                ));
            }
        }
        rows_json.push(']');
        let script = format!(
            "if(window.__glassview_default_apps){{window.__glassview_default_apps({{portable:{portable},rows:{rows_json}}});}}"
        );
        self.webview.borrow_mut().exec_script(&script);
    }

    fn arm_update_timer(&self, delay_ms: u32) {
        if self.bench_mode || !self.config.auto_check_updates || self.onboarding_active {
            return;
        }
        unsafe {
            let _ = KillTimer(self.hwnd, UPDATE_DELAY_TIMER_ID);
            let _ = SetTimer(self.hwnd, UPDATE_DELAY_TIMER_ID, delay_ms, None);
        }
    }

    fn trigger_check_update(&mut self, silent: bool) {
        if self.update_busy {
            return;
        }
        if self.update_job == Some(UpdateJob::Check) || self.update_job == Some(UpdateJob::Install)
        {
            return;
        }
        if silent && self.onboarding_active {
            return;
        }
        if self.update_job == Some(UpdateJob::BackgroundDownload) {
            if !silent {
                self.push_update_ui(true, true, 50, "正在后台下载更新包...", None, true);
            }
            return;
        }
        let url = updater::normalize_manifest_url(&self.config.update_manifest_url);
        if self.config.update_manifest_url != url {
            self.config.update_manifest_url = url.clone();
            self.config.save();
        }
        if !silent {
            self.update_status_line = "正在连接 GitHub 检查更新...".to_string();
            self.push_update_ui(false, false, 0, "", Some("正在检查更新..."), false);
        }
        let tx = self.update_tx.clone();
        self.update_job = Some(UpdateJob::Check);
        update_flow::spawn_check(
            &self.io_scheduler,
            tx,
            self.hwnd,
            WM_APP_UPDATE_EVENT,
            url,
            self.config.update_channel,
            silent,
        );
    }

    fn trigger_install_update(&mut self) {
        if self.update_busy {
            return;
        }
        let Some(info) = self.available_update.clone() else {
            return;
        };
        let manifest = info.manifest;
        if AppConfig::is_portable_mode() {
            let Some(url) = manifest.portable_url.clone() else {
                open_external_uri(self.hwnd, updater::RELEASES_PAGE_URL);
                self.push_ui_state(Some("已打开 GitHub Releases 页面"));
                return;
            };
            if !updater::manifest::is_https_url(&url) {
                self.push_ui_state(Some("便携包下载地址必须使用 HTTPS"));
                return;
            }
            open_external_uri(self.hwnd, &url);
            self.push_ui_state(Some("已在浏览器打开对应版本的便携版 ZIP 下载"));
            return;
        }
        if let Err(e) = manifest
            .validate_for_channel(updater::windows_build_number(), self.config.update_channel)
        {
            self.push_ui_state(Some(&format!("更新包校验失败: {e}")));
            return;
        }
        // Cancel any background worker before promoting to foreground install.
        self.update_cancel.store(true, AtomicOrdering::Relaxed);
        self.update_cancel = Arc::new(AtomicBool::new(false));
        self.update_busy = true;
        self.update_job = Some(UpdateJob::Install);
        let init_text = if info.cached_installer.is_some() {
            "正在复核已缓存安装包与签名..."
        } else {
            "正在连接更新服务器..."
        };
        self.push_update_ui(true, false, 2, init_text, None, true);

        let tx = self.update_tx.clone();
        update_flow::spawn_download(
            &self.io_scheduler,
            tx,
            self.hwnd,
            WM_APP_UPDATE_EVENT,
            manifest,
            self.config.update_channel,
            false,
            self.update_cancel.clone(),
        );
    }

    fn process_update_event(&mut self, ev: UpdateEvent) {
        match ev {
            UpdateEvent::CheckDone {
                silent,
                channel,
                outcome,
            } => {
                if self.update_job != Some(UpdateJob::Check)
                    || channel != self.config.update_channel
                {
                    return;
                }
                self.update_job = None;
                match outcome.result {
                    Ok(manifest) => {
                        self.arm_update_timer(UPDATE_DAILY_INTERVAL_MS);
                        let fallback_note = outcome
                            .used_fallback
                            .then_some("自定义更新源不可用，已自动回退官方源");
                        if is_newer_version(APP_VERSION, &manifest.version) {
                            let info = VerifiedUpdateInfo {
                                manifest: manifest.clone(),
                                releases: outcome.releases,
                                notes_signature_ok: outcome.notes_signature_ok,
                                cached_installer: outcome.cached_installer,
                                installer_signature_verified: outcome.installer_signature_verified,
                            };
                            let should_bg_download = !AppConfig::is_portable_mode()
                                && info.cached_installer.is_none()
                                && self.config.auto_check_updates;
                            self.update_status_line = if info.cached_installer.is_some() {
                                format!("发现新版本 v{}（已后台校验就绪）", manifest.version)
                            } else {
                                format!("发现新版本 v{}", manifest.version)
                            };
                            self.available_update = Some(info);
                            self.push_update_ui(
                                should_bg_download,
                                should_bg_download,
                                if should_bg_download { 3 } else { 0 },
                                if should_bg_download {
                                    "正在后台断点续传下载更新包..."
                                } else {
                                    ""
                                },
                                if silent { None } else { fallback_note },
                                !silent,
                            );
                            if should_bg_download {
                                self.update_cancel.store(true, AtomicOrdering::Relaxed);
                                self.update_cancel = Arc::new(AtomicBool::new(false));
                                self.update_job = Some(UpdateJob::BackgroundDownload);
                                update_flow::spawn_download(
                                    &self.io_scheduler,
                                    self.update_tx.clone(),
                                    self.hwnd,
                                    WM_APP_UPDATE_EVENT,
                                    manifest,
                                    self.config.update_channel,
                                    true,
                                    self.update_cancel.clone(),
                                );
                            }
                        } else {
                            // Clear any previously offered (or withdrawn) update immediately.
                            self.available_update = None;
                            self.update_status_line =
                                format!("已是最新版本 (v{APP_VERSION}) · GitHub Releases");
                            let msg = match fallback_note {
                                Some(note) => {
                                    format!("当前已是最新版本 (v{APP_VERSION})，{note}")
                                }
                                None => format!("当前已是最新版本 (v{APP_VERSION})"),
                            };
                            self.push_update_ui(
                                false,
                                false,
                                0,
                                "",
                                (!silent).then_some(msg.as_str()),
                                false,
                            );
                        }
                    }
                    Err(e) => {
                        self.arm_update_timer(UPDATE_RETRY_INTERVAL_MS);
                        self.update_status_line = format!("上次检查失败：{e}");
                        let msg = format!("检查更新失败: {e}");
                        self.push_update_ui(
                            false,
                            false,
                            0,
                            "",
                            (!silent).then_some(msg.as_str()),
                            false,
                        );
                    }
                }
            }
            UpdateEvent::Progress {
                pct,
                text,
                background,
            } => {
                let expected = if background {
                    UpdateJob::BackgroundDownload
                } else {
                    UpdateJob::Install
                };
                if self.update_job != Some(expected) {
                    return;
                }
                self.push_update_ui(true, background, pct, &text, None, false);
            }
            UpdateEvent::CachedReady {
                version,
                installer_path,
                signature_verified,
            } => {
                if self.update_job != Some(UpdateJob::BackgroundDownload) {
                    return;
                }
                self.update_job = None;
                if let Some(info) = self.available_update.as_mut() {
                    if info.manifest.version == version {
                        info.cached_installer = Some(installer_path);
                        info.installer_signature_verified = signature_verified;
                        self.update_status_line =
                            format!("发现新版本 v{version}（已后台校验就绪）");
                    }
                }
                self.push_update_ui(false, false, 100, "", None, false);
            }
            UpdateEvent::ReadyToInstall {
                installer_path,
                signature_verified,
            } => {
                if self.update_job != Some(UpdateJob::Install) {
                    return;
                }
                self.update_job = None;
                self.update_busy = false;
                if let Some(info) = self.available_update.as_mut() {
                    info.cached_installer = Some(installer_path.clone());
                    info.installer_signature_verified = signature_verified;
                }
                self.guard_dirty_or_run(PendingNav::ApplyUpdate(installer_path));
            }
            UpdateEvent::Failed {
                message,
                background,
            } => {
                let expected = if background {
                    UpdateJob::BackgroundDownload
                } else {
                    UpdateJob::Install
                };
                if self.update_job != Some(expected) {
                    return;
                }
                self.update_job = None;
                self.update_busy = false;
                if background {
                    self.update_status_line = format!("后台下载暂停（可续传）：{message}");
                    self.push_update_ui(false, false, 0, "", None, false);
                } else {
                    self.push_update_ui(false, false, 0, "", Some(&message), false);
                }
            }
        }
    }

    fn request_open_path(&mut self, path: PathBuf, scan_folder: bool) {
        self.codec_missing = None;
        // P3-3: opening another picture leaves the dual-image compare (and drops picture B).
        self.clear_compare_state();
        // P2-3: a new picture supersedes any pending static-rasterization dialog.
        self.clear_static_save_prompt();
        // P3-1: opening another picture leaves the colour eyedropper.
        self.exit_eyedropper(None);
        // P3-1: a new load sequence supersedes every decode still in flight. Whatever the
        // previous request was waiting for is abandoned here too: a pill it had on screen
        // comes down now, whether the new request turns out to be a cache hit or a fresh
        // worker-thread decode that arms its own 120 ms hint below.
        let gen_id = self.load_seq.issue();
        self.cancel_load_hint();

        // P3-2: this picture is being opened right now — an in-flight background decode
        // of it is redundant (its result is dropped unless the path is cached again).
        self.preload.finish_pending(&path);
        if scan_folder {
            // P3-2: a folder scan is about to replace the folder list — cached neighbours
            // from the previous folder (and their in-flight decodes / thumbnails) must not
            // linger or win over the new neighbours.
            self.preload.clear();
            self.thumb_pending.clear();
        }

        if let Some(fast) = self.preload.get(&path) {
            eprintln!(
                "[GlassView] preload cache hit: {}",
                path.file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default()
            );
            let mut fast = fast;
            fast.decode_ms = 0;
            self.apply_decoded(DecodeResultMsg {
                gen_id,
                path: path.clone(),
                result: Ok(fast),
            });
            if scan_folder {
                self.spawn_folder_scan(path);
            } else {
                self.trigger_adjacent_preload();
            }
            return;
        }

        // P3-1: only a real worker-thread decode can take long enough to need the
        // "正在解码…" pill; the 120 ms timer is armed here and disarmed the moment the
        // result lands (a fast decode never shows it).
        self.begin_load_hint(gen_id);

        let tx = self.decode_tx.clone();
        let hwnd_raw = self.hwnd.0 as isize;
        let path_clone = path.clone();

        self.decode_scheduler.submit(move || {
            let result = decode::decode_image(&path_clone);
            let _ = tx.send(DecodeResultMsg {
                gen_id,
                path: path_clone,
                result,
            });
            unsafe {
                let _ = PostMessageW(
                    HWND(hwnd_raw as *mut _),
                    WM_APP_DECODE_DONE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        });

        if scan_folder {
            self.spawn_folder_scan(path);
        }
    }

    // -----------------------------------------------------------------------------------
    // P3-1: "正在解码…" shimmer pill — only for decodes still running after 120 ms
    // -----------------------------------------------------------------------------------

    /// Monotonic milliseconds since startup (the clock `LoadingHint` works in).
    fn now_ms(&self) -> u64 {
        self.startup_instant.elapsed().as_millis() as u64
    }

    fn loading_pill_script(show: bool) -> &'static str {
        if show {
            "if(window.__glassview_loading)window.__glassview_loading(true);"
        } else {
            "if(window.__glassview_loading)window.__glassview_loading(false);"
        }
    }

    /// Arms the 120 ms one-shot timer for a decode that just started on a worker thread.
    fn begin_load_hint(&mut self, seq: u64) {
        self.load_hint.begin(seq, self.now_ms());
        unsafe {
            let _ = SetTimer(
                self.hwnd,
                LOAD_HINT_TIMER_ID,
                LOAD_HINT_DELAY_MS as u32,
                None,
            );
        }
    }

    /// `WM_TIMER(LOAD_HINT_TIMER_ID)`: show the pill if (and only if) that decode is still
    /// pending and the full delay has elapsed; otherwise re-arm for the remainder.
    fn on_load_hint_timer(&mut self) {
        let tick = self.load_hint.on_timer(self.now_ms());
        unsafe {
            let _ = KillTimer(self.hwnd, LOAD_HINT_TIMER_ID);
        }
        match tick {
            HintTick::Idle => {}
            HintTick::Show => {
                debug_assert!(self.load_hint.is_visible());
                let script = Self::loading_pill_script(true);
                self.webview.borrow_mut().exec_script(script);
            }
            HintTick::ReArm(ms) => unsafe {
                let _ = SetTimer(self.hwnd, LOAD_HINT_TIMER_ID, ms, None);
            },
        }
    }

    /// The decode `seq` finished (Ok or Err): disarms the timer and hides the pill right
    /// away when it was on screen. A stale sequence is ignored.
    fn finish_load_hint(&mut self, seq: u64) {
        let was_visible = self.load_hint.finish(seq);
        unsafe {
            let _ = KillTimer(self.hwnd, LOAD_HINT_TIMER_ID);
        }
        if was_visible {
            let script = Self::loading_pill_script(false);
            self.webview.borrow_mut().exec_script(script);
        }
    }

    /// Abandons a pending decode hint (clipboard paste / welcome screen): the pill, if it
    /// was visible, disappears immediately.
    fn cancel_load_hint(&mut self) {
        let was_visible = self.load_hint.cancel();
        unsafe {
            let _ = KillTimer(self.hwnd, LOAD_HINT_TIMER_ID);
        }
        if was_visible {
            let script = Self::loading_pill_script(false);
            self.webview.borrow_mut().exec_script(script);
        }
    }

    // -----------------------------------------------------------------------------------
    // P3-1: canvas colour eyedropper (View mode, K / context menu)
    // -----------------------------------------------------------------------------------

    /// P3-1: arms the eyedropper. Only meaningful in View mode with a picture on the canvas
    /// (the picker samples the original frame under the cursor).
    fn enter_eyedropper(&mut self) {
        if !can_enter_eyedropper(self.mode, self.current_asset.is_some()) || self.eyedropper {
            return;
        }
        // P3-3: the eyedropper samples the single-picture canvas — leave compare first.
        if self.compare.is_some() {
            self.exit_compare(false);
        }
        // P3-2: the picker samples pixels of the current picture — a slideshow pauses.
        self.auto_pause_slideshow();
        // Any canvas context menu gives way to the picker.
        self.context_menu_open = false;
        self.eyedropper = true;
        self.eyedropper_hud_visible = false;
        self.webview.borrow_mut().exec_script(
            "if(window.__glassview_close_context_menu)window.__glassview_close_context_menu();\
             if(window.__glassview_eyedropper)window.__glassview_eyedropper({active:true,visible:false});",
        );
        unsafe {
            let cur = LoadCursorW(None, IDC_CROSS).unwrap_or_default();
            SetCursor(cur);
        }
        self.push_ui_state(Some("取色吸管：点击图片像素复制 #RRGGBB，Esc 退出"));
    }

    /// P3-1: leaves the eyedropper (Esc / right-click / copy / mode or image change). The
    /// optional toast is announced through the normal state push.
    fn exit_eyedropper(&mut self, toast: Option<&str>) {
        if !self.eyedropper {
            return;
        }
        self.eyedropper = false;
        self.eyedropper_hud_visible = false;
        self.webview.borrow_mut().exec_script(
            "if(window.__glassview_eyedropper)window.__glassview_eyedropper({active:false,visible:false});",
        );
        unsafe {
            let cur = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
            SetCursor(cur);
        }
        if let Some(t) = toast {
            self.push_ui_state(Some(t));
        }
    }

    fn toggle_eyedropper(&mut self) {
        if self.eyedropper {
            self.exit_eyedropper(Some("已退出取色吸管"));
        } else {
            self.enter_eyedropper();
        }
    }

    /// P3-1: the sampled pixel under client pixel `(sx, sy)`: its `#RRGGBB` text and the
    /// JSON payload for the floating HUD — original pixel coordinates, un-premultiplied
    /// straight `#RRGGBB` / RGBA, the 7×7 magnifier patch, and the cursor position in CSS
    /// px. `None` when the cursor is not over a pixel of the picture.
    fn eyedropper_sample(&self, sx: i32, sy: i32) -> Option<(String, String)> {
        let frame = self.current_frame()?;
        let renderer = self.renderer.as_ref()?;
        let pt = renderer.screen_to_image(sx as f32, sy as f32, &self.view, &self.doc, self.mode);
        let (ix, iy, c) = eyedropper::sample_frame(frame, pt.x, pt.y)?;
        let patch = eyedropper::magnifier_patch(frame, ix, iy);
        let mut patch_json = String::with_capacity(patch.len() * 16 + 2);
        patch_json.push('[');
        for (i, cell) in patch.iter().enumerate() {
            if i > 0 {
                patch_json.push(',');
            }
            match cell {
                Some([r, g, b, a]) => patch_json.push_str(&format!("[{r},{g},{b},{a}]")),
                None => patch_json.push_str("null"),
            }
        }
        patch_json.push(']');
        let dpi = self.webview.borrow().dpi_scale();
        let cx = sx as f32 / dpi;
        let cy = sy as f32 / dpi;
        let hex = c.hex();
        let payload = format!(
            "{{active:true,visible:true,cx:{cx:.1},cy:{cy:.1},x:{ix},y:{iy},hex:\"{hex}\",rgba_text:\"{}\",rgba:[{},{},{},{}],patch:{patch_json}}}",
            c.rgba_text(),
            c.r,
            c.g,
            c.b,
            c.a
        );
        Some((hex, payload))
    }

    fn eyedropper_script(&self, payload: &str) {
        let script =
            format!("if(window.__glassview_eyedropper)window.__glassview_eyedropper({payload});");
        self.webview.borrow_mut().exec_script(&script);
    }

    /// P3-1: a mouse move over the canvas while the eyedropper is armed — recompute the
    /// sample and push it to the HUD. Moving onto the UI chrome (or off the picture) hides
    /// the HUD instead of leaving a stale tag floating.
    fn update_eyedropper_at(&mut self, sx: i32, sy: i32) {
        if !self.eyedropper {
            return;
        }
        if self.webview.borrow().is_point_in_ui(sx, sy) {
            self.hide_eyedropper_hud();
            return;
        }
        match self.eyedropper_sample(sx, sy) {
            Some((_hex, payload)) => {
                self.eyedropper_hud_visible = true;
                self.eyedropper_script(&payload);
            }
            None => self.hide_eyedropper_hud(),
        }
    }

    fn hide_eyedropper_hud(&mut self) {
        if self.eyedropper_hud_visible {
            self.eyedropper_hud_visible = false;
            self.eyedropper_script("{active:true,visible:false}");
        }
    }

    /// P3-1: left click while the eyedropper is armed — copy the sampled `#RRGGBB` as plain
    /// text, announce it with a toast and leave the picker. A click off the picture only
    /// reminds the user to click a pixel.
    fn eyedropper_click(&mut self, sx: i32, sy: i32) {
        if !self.eyedropper {
            return;
        }
        let hex = match self.eyedropper_sample(sx, sy) {
            Some((hex, _payload)) => hex,
            None => {
                self.push_ui_state(Some("请点击图片像素取色"));
                return;
            }
        };
        match clipboard::copy_text_to_clipboard(self.hwnd, &hex) {
            Ok(()) => self.exit_eyedropper(Some(&format!("已复制 {hex}"))),
            Err(err) => self.exit_eyedropper(Some(&format!("复制失败: {err}"))),
        }
    }

    /// P3-1: pixel grid toggle (G key / context menu / settings switch).
    fn set_pixel_grid(&mut self, on: bool, announce: bool) {
        self.config.pixel_grid = on;
        self.config.save();
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.pixel_grid = on;
        }
        self.render_now();
        if announce {
            self.push_ui_state(Some(if on {
                "已开启高倍像素网格（≥800%）"
            } else {
                "已关闭高倍像素网格"
            }));
        }
    }

    // -----------------------------------------------------------------------------------
    // P3-2: F11 borderless fullscreen + F5 slideshow
    // -----------------------------------------------------------------------------------

    /// P3-2: F11 — enter borderless fullscreen on the window's current monitor, or leave
    /// it and put the window back exactly where it was (rect / maximized / rounded corners).
    fn toggle_fullscreen(&mut self) {
        if self.fullscreen.is_some() {
            self.exit_fullscreen(true);
        } else {
            self.enter_fullscreen();
        }
    }

    fn enter_fullscreen(&mut self) {
        unsafe {
            let mut rc = RECT::default();
            if GetWindowRect(self.hwnd, &mut rc).is_err() {
                return;
            }
            let monitor = MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if !GetMonitorInfoW(monitor, &mut mi).as_bool() {
                return;
            }
            let saved = FullscreenSaved {
                rect: WindowBox::from_rect(rc),
                maximized: IsZoomed(self.hwnd).as_bool(),
                // GWL_STYLE carries the WS_MAXIMIZE / WS_MINIMIZE state bits too: strip them
                // so re-applying the saved style can never fake a maximized window (the
                // maximized state is restored explicitly through ShowWindow(SW_MAXIMIZE)).
                style: (GetWindowLongPtrW(self.hwnd, GWL_STYLE) as u32)
                    & !(WS_MAXIMIZE.0 | WS_MINIMIZE.0),
            };
            // Remember the snapshot BEFORE resizing: SetWindowPos below delivers WM_SIZE
            // synchronously and the corner preference / UI state it pushes must already
            // see the fullscreen flag.
            self.fullscreen = Some(saved);
            // The restored geometry (rcNormalPosition) for the way back: a maximized window
            // returns to this rect first and is then maximized normally, so it regains the
            // exact same maximized rectangle.
            let mut wp = WINDOWPLACEMENT {
                length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            self.fullscreen_normal_rect = if GetWindowPlacement(self.hwnd, &mut wp).is_ok() {
                Some(WindowBox::from_rect(wp.rcNormalPosition))
            } else {
                None
            };
            // Leave the maximized state first so the borderless window covers exactly the
            // monitor rect (a maximized window keeps its invisible resize overhang).
            if saved.maximized {
                let _ = ShowWindow(self.hwnd, SW_RESTORE);
            }
            // Borderless: drop the resize frame and the min / max boxes while fullscreen.
            let full_style = saved.style & !(WS_THICKFRAME.0 | WS_MAXIMIZEBOX.0 | WS_MINIMIZEBOX.0);
            let _ = SetWindowLongPtrW(self.hwnd, GWL_STYLE, full_style as isize);
            let mon = mi.rcMonitor;
            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOP,
                mon.left,
                mon.top,
                mon.right - mon.left,
                mon.bottom - mon.top,
                SWP_FRAMECHANGED,
            );
            apply_window_corner_preference(self.hwnd, true);
            eprintln!(
                "[GlassView] fullscreen on: monitor {}x{} at ({},{}), saved rect ({},{},{},{}) maximized={}",
                mon.right - mon.left,
                mon.bottom - mon.top,
                mon.left,
                mon.top,
                saved.rect.left,
                saved.rect.top,
                saved.rect.right,
                saved.rect.bottom,
                saved.maximized
            );
        }
        // P3-4 fix: push the state FIRST (the UI's `__glassview_update` re-shows the chrome
        // through wakeChrome), THEN drop the floating chrome — fullscreen opens clean on
        // the very first frame and the picture is unobstructed right away.
        self.push_ui_state(Some("已进入全屏（F11 或 Esc 退出）"));
        self.webview.borrow_mut().exec_script(
            "if(window.__glassview_enter_fullscreen)window.__glassview_enter_fullscreen();",
        );
    }

    /// P3-2: leave fullscreen — restore the saved window style, then either maximize again
    /// (it was maximized) or move back to the exact saved rectangle, and let the corner
    /// preference follow (rounded restored / square maximized).
    fn exit_fullscreen(&mut self, announce: bool) {
        let Some(saved) = self.fullscreen.take() else {
            return;
        };
        unsafe {
            let _ = SetWindowLongPtrW(self.hwnd, GWL_STYLE, saved.style as isize);
            // Flush the restored frame metrics first: without SWP_FRAMECHANGED the window
            // manager would still compute the maximized rect from the borderless fullscreen
            // frame and the re-maximized window would lose its 7px border overhang.
            let _ = SetWindowPos(
                self.hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED,
            );
            match fullscreen_restore_plan(&saved) {
                RestorePlan::Maximized => {
                    // Put the window back at its restored geometry first, then maximize
                    // through the normal ShowWindow path — the same path a user maximize
                    // takes, so the maximized rect (with its 7px border overhang) is
                    // identical to the one before F11.
                    if let Some(n) = self.fullscreen_normal_rect.take() {
                        let _ = SetWindowPos(
                            self.hwnd,
                            None,
                            n.left,
                            n.top,
                            n.width(),
                            n.height(),
                            SWP_NOZORDER | SWP_FRAMECHANGED,
                        );
                    }
                    let _ = ShowWindow(self.hwnd, SW_MAXIMIZE);
                }
                RestorePlan::RestoreTo(b) => {
                    self.fullscreen_normal_rect = None;
                    let _ = SetWindowPos(
                        self.hwnd,
                        None,
                        b.left,
                        b.top,
                        b.width(),
                        b.height(),
                        SWP_NOZORDER | SWP_FRAMECHANGED,
                    );
                }
            }
            apply_window_corner_preference(self.hwnd, false);
            eprintln!(
                "[GlassView] fullscreen off: restored {} (saved rect ({},{},{},{}) maximized={})",
                if saved.maximized { "maximized" } else { "rect" },
                saved.rect.left,
                saved.rect.top,
                saved.rect.right,
                saved.rect.bottom,
                saved.maximized
            );
        }
        self.webview.borrow_mut().exec_script(
            "if(window.__glassview_exit_fullscreen)window.__glassview_exit_fullscreen();",
        );
        if announce {
            self.push_ui_state(Some("已退出全屏"));
        } else {
            self.push_ui_state(None);
        }
    }

    /// P3-2: whether a slideshow tick may advance right now (see `slideshow_stage_clear`).
    fn slideshow_stage_clear(&self) -> bool {
        slideshow_stage_clear(SlideshowStage {
            view_mode: self.mode == EditorMode::View,
            has_image: self.current_asset.is_some(),
            folder_count: self.folder_nav.files.len(),
            popover_open: self.popover_open,
            context_menu_open: self.context_menu_open,
            ime_active: self.ime_active,
            eyedropper: self.eyedropper,
            dirty: self.doc.dirty,
            modal_open: self.pending_nav.is_some()
                || self.pending_recycle.is_some()
                || self.pending_static_save.is_some()
                || self.native_modal_open,
            compare_active: self.compare.is_some(),
            stitch_open: self.stitch.is_some(),
        })
    }

    /// P3-2: F5 / context menu — start or stop the slideshow.
    fn toggle_slideshow(&mut self) {
        if self.slideshow.active {
            self.stop_slideshow(true);
        } else {
            self.start_slideshow();
        }
    }

    fn start_slideshow(&mut self) {
        if self.mode != EditorMode::View || self.current_asset.is_none() {
            return;
        }
        if self.folder_nav.files.len() <= 1 {
            self.push_ui_state(Some("当前文件夹只有一张图片，无法播放幻灯片"));
            return;
        }
        if self.doc.dirty {
            self.push_ui_state(Some("请先保存或放弃未保存的标注，再开始幻灯片"));
            return;
        }
        // P3-3: a slideshow pages through pictures — the fixed A/B compare gives way.
        if self.compare.is_some() {
            self.exit_compare(false);
        }
        self.slideshow.start(self.config.slideshow_interval_ms);
        self.arm_slideshow_timer();
        eprintln!(
            "[GlassView] slideshow start: interval={}ms files={} index={}",
            self.slideshow.interval_ms,
            self.folder_nav.files.len(),
            self.folder_nav.index + 1
        );
        self.push_ui_state(Some("幻灯片播放中 · Space 暂停 · Esc 退出"));
    }

    fn stop_slideshow(&mut self, announce: bool) {
        if !self.slideshow.active {
            return;
        }
        self.slideshow.stop();
        unsafe {
            let _ = KillTimer(self.hwnd, SLIDESHOW_TIMER_ID);
        }
        eprintln!("[GlassView] slideshow stop");
        if announce {
            self.push_ui_state(Some("已退出幻灯片"));
        } else {
            self.push_ui_state(None);
        }
    }

    /// Space while a slideshow is active: flip paused / playing and (re)arm the timer.
    fn toggle_slideshow_pause(&mut self) {
        if !self.slideshow.active {
            return;
        }
        let paused = self.slideshow.toggle_pause();
        if paused {
            unsafe {
                let _ = KillTimer(self.hwnd, SLIDESHOW_TIMER_ID);
            }
            eprintln!("[GlassView] slideshow pause (space)");
            self.push_ui_state(Some("幻灯片已暂停 · Space 继续"));
        } else {
            self.arm_slideshow_timer();
            eprintln!("[GlassView] slideshow resume (space)");
            self.push_ui_state(Some("幻灯片继续播放"));
        }
    }

    /// P3-4 fix: brackets a blocking native Win32 dialog (open / save / print). While it is
    /// on screen the slideshow must not turn pages behind it: a running slideshow is
    /// auto-paused first, and `native_modal_open` keeps `slideshow_stage_clear` false for
    /// any WM_TIMER the dialog's own modal loop keeps dispatching.
    fn with_native_modal<T>(&mut self, f: impl FnOnce() -> T) -> T {
        self.auto_pause_slideshow();
        self.native_modal_open = true;
        let out = f();
        self.native_modal_open = false;
        out
    }

    /// P3-2: auto-pause hook — opening a popover, entering Annotate / Crop, the eyedropper,
    /// the IME box or the Recycle Bin dialog pauses a running slideshow (with a hint).
    fn auto_pause_slideshow(&mut self) {
        if self.slideshow.pause() {
            unsafe {
                let _ = KillTimer(self.hwnd, SLIDESHOW_TIMER_ID);
            }
            eprintln!("[GlassView] slideshow auto-pause (stage blocked)");
            self.push_ui_state(Some("幻灯片已暂停 · Space 继续"));
        }
    }

    /// (Re)arms the slideshow timer for a full interval from now. No-op unless the
    /// slideshow is actively playing.
    fn arm_slideshow_timer(&self) {
        if self.slideshow.is_running() {
            unsafe {
                let _ = SetTimer(
                    self.hwnd,
                    SLIDESHOW_TIMER_ID,
                    self.slideshow.interval_ms,
                    None,
                );
            }
        }
    }

    /// Manual ←/→ during a running slideshow restarts the interval for the new picture.
    fn rearm_slideshow_timer(&self) {
        self.arm_slideshow_timer();
    }

    /// P3-2: slideshow timer tick — advance one picture when the stage is clear, otherwise
    /// pause automatically instead of skipping past pictures behind a dialog.
    fn on_slideshow_tick(&mut self) {
        match self.slideshow.on_tick(self.slideshow_stage_clear()) {
            SlideshowTick::Idle => {}
            SlideshowTick::AutoPaused => {
                self.push_ui_state(Some("幻灯片已暂停 · Space 继续"));
            }
            SlideshowTick::Advance => {
                self.nav_direction = 1;
                eprintln!(
                    "[GlassView] slideshow advance: {} -> next",
                    self.folder_nav.index + 1
                );
                self.execute_nav(PendingNav::StepFolder(1));
                self.arm_slideshow_timer();
            }
        }
    }

    fn set_slideshow_interval(&mut self, ms: u32) {
        let snapped = snap_slideshow_interval(ms);
        self.config.slideshow_interval_ms = snapped;
        self.config.save();
        if self.slideshow.active {
            self.slideshow.interval_ms = snapped;
            if self.slideshow.is_running() {
                self.arm_slideshow_timer();
            }
        }
        self.push_ui_state(Some(&format!("幻灯片间隔已设为 {} 秒", snapped / 1000)));
    }

    fn spawn_folder_scan(&mut self, path: PathBuf) {
        self.folder_scan_seq = self.folder_scan_seq.wrapping_add(1);
        let seq = self.folder_scan_seq;
        let ftx = self.folder_tx.clone();
        let hwnd_raw = self.hwnd.0 as isize;
        // P3-2: the scan itself applies the persisted sort key, so the folder list is
        // already in the right order when it lands (and the current file stays selected).
        let sort = self.sort_spec();
        let scan_path = path.clone();
        self.io_scheduler.submit(move || {
            let nav = FolderNav::scan_for_with(&scan_path, sort);
            let _ = ftx.send(FolderScanResult { seq, path, nav });
            unsafe {
                let _ = PostMessageW(
                    HWND(hwnd_raw as *mut _),
                    WM_APP_FOLDER_SCANNED,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        });
    }

    /// P3-2: the current folder sort (key + direction) from the persisted config.
    fn sort_spec(&self) -> SortSpec {
        SortSpec {
            mode: self.config.sort_mode,
            ascending: self.config.sort_ascending,
        }
    }

    /// P3-2: background pre-decode of the ±1 folder neighbours. The plan is direction-first
    /// (the neighbour the user is stepping toward is decoded first), skips the open
    /// picture, anything already cached or in flight, and files already known to be too
    /// big to cache. One worker thread decodes the plan in order so the preferred
    /// neighbour lands first even when both are queued.
    fn trigger_adjacent_preload(&mut self) {
        let neighbours = self.folder_nav.adjacent_paths_dir(self.nav_direction);
        let current = self.current_path.clone();
        let jobs = self.preload.plan(&neighbours, current.as_deref());
        if jobs.is_empty() {
            return;
        }
        eprintln!(
            "[GlassView] preload plan (dir {}): {}",
            self.nav_direction,
            jobs.iter()
                .map(|p| p
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default())
                .collect::<Vec<_>>()
                .join(", ")
        );
        let epoch = self.preload.epoch();
        let tx = self.preload_tx.clone();
        let hwnd_raw = self.hwnd.0 as isize;
        let cancel_jobs = jobs.clone();
        let cancel_tx = tx.clone();
        self.preload_scheduler.submit_with_cancel(
            move || {
                for p in jobs {
                    let asset = decode::decode_image(&p)
                        .ok()
                        .filter(|a| a.approx_bytes() <= MAX_SINGLE_BYTES);
                    let _ = tx.send(PreloadResultMsg {
                        epoch,
                        path: p,
                        asset,
                    });
                    unsafe {
                        let _ = PostMessageW(
                            HWND(hwnd_raw as *mut _),
                            WM_APP_PRELOAD_DONE,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
            },
            move || {
                for p in cancel_jobs {
                    let _ = cancel_tx.send(PreloadResultMsg {
                        epoch,
                        path: p,
                        asset: None,
                    });
                }
                unsafe {
                    let _ = PostMessageW(
                        HWND(hwnd_raw as *mut _),
                        WM_APP_PRELOAD_DONE,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            },
        );
    }

    /// P3-2: inserts into the bounded LRU (never evicting the open picture; oversize
    /// assets are refused inside the cache).
    fn insert_cache(&mut self, path: PathBuf, asset: DecodedAsset) {
        let bytes = asset.approx_bytes();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let keep = self.current_path.clone();
        if self.preload.insert(path, asset, keep.as_deref()) {
            eprintln!("[GlassView] preload cached: {name} ({bytes} B)");
        } else {
            eprintln!("[GlassView] preload skipped (over single-image limit): {name} ({bytes} B)");
        }
    }

    /// P3-2: a folder scan landed — swap in the sorted list, invalidate everything that
    /// belonged to the previous order, and pre-decode the new neighbours.
    fn adopt_folder_scan(&mut self, nav: FolderNav) {
        self.folder_nav = nav;
        self.preload.clear();
        self.thumb_pending.clear();
        self.order_epoch = self.order_epoch.wrapping_add(1);
    }

    /// P3-2: re-sorts the in-memory folder list under the current sort spec (e.g. after
    /// an overwrite save changed the file's size / mtime), keeping the open picture
    /// selected. Returns `true` when the order actually changed.
    fn resort_folder_keep_current(&mut self) -> bool {
        if self.folder_nav.files.len() <= 1 {
            return false;
        }
        let before = self.folder_nav.files.clone();
        let spec = self.sort_spec();
        let idx = self.folder_nav.resort(self.current_path.as_deref(), spec);
        if let Some(i) = idx {
            self.folder_nav.index = i;
        }
        before != self.folder_nav.files
    }

    /// P3-2: applies a new sort key / direction: persists it, re-sorts the open folder
    /// while keeping the current picture selected, invalidates the pre-decode cache and
    /// the in-flight thumbnails (the neighbour set and the strip order both changed),
    /// then refreshes the page indicator and the filmstrip through `push_ui_state`.
    fn set_sort(&mut self, mode: SortMode, ascending: bool) {
        let changed = self.config.sort_mode != mode || self.config.sort_ascending != ascending;
        self.config.sort_mode = mode;
        self.config.sort_ascending = ascending;
        self.config.save();
        if !changed {
            return;
        }
        self.preload.clear();
        self.thumb_pending.clear();
        self.order_epoch = self.order_epoch.wrapping_add(1);
        if self.folder_nav.files.len() > 1 {
            let spec = self.sort_spec();
            if let Some(i) = self.folder_nav.resort(self.current_path.as_deref(), spec) {
                self.folder_nav.index = i;
            }
        }
        // P3-2: the clear above dropped the open picture too — put it back so stepping
        // away and returning still hits, then warm the neighbours in the new order.
        if let (Some(path), Some(asset)) = (self.current_path.clone(), self.current_asset.clone()) {
            self.insert_cache(path, asset);
        }
        self.trigger_adjacent_preload();
        eprintln!(
            "[GlassView] sort: {} {} (index {}/{})",
            mode.as_str(),
            if ascending { "asc" } else { "desc" },
            self.folder_nav.index + 1,
            self.folder_nav.files.len()
        );
        let dir = if ascending { "升序" } else { "降序" };
        self.push_ui_state(Some(&format!("已按{}（{dir}）排列", mode.label())));
    }

    // -----------------------------------------------------------------------------------
    // P3-3: dual-image compare (View mode: split-wipe / side-by-side) + native print
    // -----------------------------------------------------------------------------------

    /// Client-area size in physical pixels (the D2D viewport and the mouse coordinates).
    fn canvas_size(&self) -> (f32, f32) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        (
            ((rc.right - rc.left).max(1)) as f32,
            ((rc.bottom - rc.top).max(1)) as f32,
        )
    }

    fn compare_active(&self) -> bool {
        self.compare.is_some()
    }

    /// Drops the compare state and the renderer's second picture without rendering or
    /// announcing (used when another picture is opened, an editing mode is entered, the
    /// welcome screen returns…). Bumps `compare_seq` so a still-running B decode is dropped.
    fn clear_compare_state(&mut self) {
        self.compare_seq = self.compare_seq.wrapping_add(1);
        if self.compare.take().is_some() {
            if let Some(renderer) = self.renderer.as_mut() {
                renderer.clear_compare();
            }
        }
    }

    /// Pushes the compare layout + divider onto the renderer.
    fn apply_compare_to_renderer(&mut self) {
        let spec = self.compare.as_ref().map(|c| CompareSpec {
            mode: c.mode,
            split: c.split,
        });
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.set_compare(spec);
        }
    }

    /// Leaves the compare view back to the normal single-picture canvas.
    fn exit_compare(&mut self, announce: bool) {
        if self.compare.is_none() {
            return;
        }
        self.clear_compare_state();
        self.view.fit_mode = true;
        self.render_now();
        if announce {
            self.push_ui_state(Some("已退出双图对比"));
        } else {
            self.push_ui_state(None);
        }
    }

    /// `V`: compare with the next picture (split-wipe) — or leave the compare if active.
    fn toggle_compare(&mut self) {
        if self.compare_active() {
            self.exit_compare(true);
        } else {
            self.compare_with_next(CompareMode::Split);
        }
    }

    /// 与下一张对比: compares the current picture with the next file of the folder list
    /// (wrapping around at the end). Refuses clipboard images / single-picture folders.
    fn compare_with_next(&mut self, mode: CompareMode) {
        if self.mode != EditorMode::View || self.current_asset.is_none() {
            return;
        }
        let len = self.folder_nav.files.len();
        let cur = match self.current_path.as_deref() {
            Some(p) => folder_nav::index_of(&self.folder_nav.files, p),
            None => None,
        };
        let next = cur.and_then(|i| compare::next_compare_index(i, len));
        let Some(next) = next else {
            self.push_ui_state(Some("当前文件夹没有可对比的下一张图片"));
            return;
        };
        let Some(path) = self.folder_nav.files.get(next).cloned() else {
            return;
        };
        if Some(&path) == self.current_path.as_ref() {
            return;
        }
        self.request_compare_b(path, mode);
    }

    /// 选择图片对比…: picks picture B with the native open dialog.
    fn compare_pick(&mut self, mode: CompareMode) {
        if self.mode != EditorMode::View || self.current_asset.is_none() {
            return;
        }
        // P3-4 fix: the native file dialog runs its own modal loop — pause the slideshow
        // and flag the modal so no WM_TIMER pages pictures behind the dialog.
        let hwnd = self.hwnd;
        let Some(path) = self.with_native_modal(|| open_file_dialog(hwnd)) else {
            return;
        };
        if Some(&path) == self.current_path.as_ref() {
            self.push_ui_state(Some("请选择另一张图片进行对比"));
            return;
        }
        self.request_compare_b(path, mode);
    }

    /// Loads picture B: pre-decode cache hit → instant; otherwise a worker decode whose
    /// result arrives through `WM_APP_COMPARE_DONE` (stale sequences are dropped).
    fn request_compare_b(&mut self, path: PathBuf, mode: CompareMode) {
        if self.mode != EditorMode::View || self.current_asset.is_none() {
            return;
        }
        // Compare is a View-mode surface: a slideshow / eyedropper gives way to it.
        self.stop_slideshow(false);
        self.exit_eyedropper(None);
        let seq = self.compare_seq.wrapping_add(1);
        self.compare_seq = seq;
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if let Some(asset) = self.preload.get(&path) {
            eprintln!("[GlassView] compare B from preload cache: {name}");
            self.apply_compare_result(CompareResultMsg {
                seq,
                path: Some(path),
                name,
                mode,
                result: Ok(asset),
            });
            return;
        }
        let tx = self.compare_tx.clone();
        let hwnd_raw = self.hwnd.0 as isize;
        let path_for_thread = path.clone();
        let name_for_thread = name.clone();
        self.compare_scheduler.submit(move || {
            let result = decode::decode_image(&path_for_thread).map_err(|e| e.to_string());
            let _ = tx.send(CompareResultMsg {
                seq,
                path: Some(path_for_thread),
                name: name_for_thread,
                mode,
                result,
            });
            unsafe {
                let _ = PostMessageW(
                    HWND(hwnd_raw as *mut _),
                    WM_APP_COMPARE_DONE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        });
    }

    /// Picture B arrived (cache hit or worker decode): upload it to the renderer's second
    /// slot, enter / re-target the compare and fit both pictures on screen.
    fn apply_compare_result(&mut self, msg: CompareResultMsg) {
        if msg.seq != self.compare_seq {
            return;
        }
        if self.mode != EditorMode::View || self.current_asset.is_none() {
            return;
        }
        let asset = match msg.result {
            Ok(asset) => asset,
            Err(err) => {
                self.push_ui_state(Some(&format!("无法打开对比图片: {err}")));
                return;
            }
        };
        let frame = asset.primary_frame().clone();
        let uploaded = match self.renderer.as_mut() {
            Some(renderer) => renderer.upload_compare_frame(&frame),
            None => Err("renderer unavailable".to_string()),
        };
        if let Err(err) = uploaded {
            // A dead device noticed during the upload: rebuild once and retry, like A.
            let loss = self
                .renderer
                .as_mut()
                .and_then(|renderer| renderer.take_pending_device_loss());
            match loss {
                Some(kind) if self.rebuild_renderer(kind) => {
                    if let Some(renderer) = self.renderer.as_mut() {
                        let _ = renderer.upload_compare_frame(&frame);
                    }
                }
                _ => {
                    self.push_ui_state(Some(&format!("无法进入对比: {err}")));
                    return;
                }
            }
        }
        // Freeze picture A's animation while comparing so the comparison stays stable.
        self.stop_anim_timer();
        self.anim_playing = false;
        let split = self
            .compare
            .as_ref()
            .map(|c| c.split)
            .unwrap_or(compare::SPLIT_DEFAULT);
        let mode = msg.mode;
        self.compare = Some(CompareState {
            path_b: msg.path,
            name_b: msg.name,
            asset_b: asset,
            mode,
            split,
        });
        self.apply_compare_to_renderer();
        self.view.fit_mode = true;
        self.render_now();
        eprintln!(
            "[GlassView] compare on: {} ({}) a={} b={}",
            mode.label(),
            mode.as_str(),
            self.current_path
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default(),
            self.compare
                .as_ref()
                .map(|c| c.name_b.clone())
                .unwrap_or_default()
        );
        let hint = match mode {
            CompareMode::Split => "已进入卷帘对比 · 拖动分割线手柄 · Esc 退出",
            CompareMode::SideBySide => "已进入并排对比 · 同步缩放拖拽 · Esc 退出",
        };
        self.push_ui_state(Some(hint));
    }

    /// 卷帘 / 并排 switch (compare bar, context-menu flyout, host). Without an active
    /// compare it behaves like 与下一张对比 in that layout.
    fn set_compare_mode(&mut self, mode: CompareMode) {
        let Some(c) = self.compare.as_mut() else {
            self.compare_with_next(mode);
            return;
        };
        if c.mode == mode {
            return;
        }
        c.mode = mode;
        self.apply_compare_to_renderer();
        self.view.fit_mode = true;
        self.render_now();
        eprintln!("[GlassView] compare mode: {}", mode.as_str());
        self.push_ui_state(Some(match mode {
            CompareMode::Split => "已切换为卷帘对比",
            CompareMode::SideBySide => "已切换为并排对比（同步缩放 / 拖拽）",
        }));
    }

    /// 交换 A/B: picture B becomes the current picture and the old A becomes B. Refused
    /// while the current picture has unsaved annotation edits (they belong to A's document).
    fn swap_compare(&mut self) {
        let Some(c) = self.compare.clone() else {
            return;
        };
        if self.doc.dirty {
            self.push_ui_state(Some("当前图片有未保存的标注，请先保存后再交换 A/B"));
            return;
        }
        let Some(old_asset) = self.current_asset.clone() else {
            return;
        };
        let old_path = self.current_path.clone();
        let old_name = old_path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| CLIPBOARD_IMAGE_NAME.to_string());
        let frame_a = c.asset_b.primary_frame().clone();
        if self.upload_frame_recovering(&frame_a).is_err() {
            self.push_ui_state(Some("交换失败: 无法将图片上传到画布"));
            return;
        }
        self.stop_anim_timer();
        self.anim_playing = false;
        self.current_path = c.path_b.clone();
        self.current_asset = Some(c.asset_b);
        self.current_frame_idx = 0;
        self.doc.reset();
        // The folder cursor follows the new A when it lives in the open folder.
        if let Some(idx) =
            compare::index_after_swap(&self.folder_nav.files, self.current_path.as_deref())
        {
            self.folder_nav.index = idx;
        }
        if let Some(p) = old_path.clone() {
            self.insert_cache(p, old_asset.clone());
        }
        self.compare = Some(CompareState {
            path_b: old_path,
            name_b: old_name,
            asset_b: old_asset.clone(),
            mode: c.mode,
            split: c.split,
        });
        // P3-3: the old A now lives in the renderer's second slot (B) — upload it there
        // before the next frame, otherwise the right-hand side would keep the old B pixels.
        if let Some(renderer) = self.renderer.as_mut() {
            let _ = renderer.upload_compare_frame(old_asset.primary_frame());
        }
        self.apply_compare_to_renderer();
        self.view.fit_mode = true;
        self.render_now();
        eprintln!("[GlassView] compare swap A/B");
        self.push_ui_state(Some("已交换 A/B"));
        self.trigger_adjacent_preload();
    }

    /// P3-3: Ctrl+P / context-menu 打印 — composites the current document (crop, rotation,
    /// annotations) and prints it through the native Windows print dialog. With no picture
    /// on the canvas it returns silently (no dialog); cancelling the dialog is silent too.
    fn print_current(&mut self) {
        let Some(frame) = self.current_frame().cloned() else {
            return;
        };
        let composite = match export::composite_document(&frame, &self.doc) {
            Ok(c) => c,
            Err(err) => {
                self.push_ui_state(Some(&format!("打印失败: {err}")));
                return;
            }
        };
        let doc_name = match self.current_path.as_ref() {
            Some(p) => p
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("GlassView")
                .to_string(),
            None => CLIPBOARD_IMAGE_NAME.to_string(),
        };
        eprintln!(
            "[GlassView] print: {}x{} composite -> PrintDlgW",
            composite.width, composite.height
        );
        // P3-4 fix: PrintDlgW is a blocking native dialog — pause the slideshow and flag
        // the modal first so it never pages behind the print dialog.
        let hwnd = self.hwnd;
        let outcome = self.with_native_modal(|| print::print_frame(hwnd, &composite, &doc_name));
        match outcome {
            Ok(PrintOutcome::Cancelled) => {
                eprintln!("[GlassView] print cancelled");
            }
            Ok(PrintOutcome::Printed) => {
                self.push_ui_state(Some("已发送到打印机"));
            }
            Err(err) => {
                eprintln!("[GlassView] print failed: {err}");
                self.push_ui_state(Some(&format!("打印失败: {err}")));
            }
        }
    }
    // -----------------------------------------------------------------------------------
    // P2-1: filmstrip thumbnails, info overlay, Recycle Bin & canvas context menu
    // -----------------------------------------------------------------------------------

    /// Identity of the folder the filmstrip currently shows: its directory path plus the
    /// sort key / direction and the order epoch (empty for a clipboard image or the
    /// welcome screen). Pushed to the UI as `folder_token` and stamped on every thumbnail
    /// response, so a batch decoded while the user navigated away — or before a sort
    /// change reordered the strip — is ignored instead of painting into the wrong tile.
    fn folder_token(&self) -> String {
        let dir = self
            .current_path
            .as_ref()
            .and_then(|p| p.parent())
            .map(|dir| dir.to_string_lossy().to_string())
            .unwrap_or_default();
        if dir.is_empty() {
            return String::new();
        }
        format!(
            "{}|{}|{}|{}",
            dir,
            self.config.sort_mode.as_str(),
            if self.config.sort_ascending {
                "asc"
            } else {
                "desc"
            },
            self.order_epoch
        )
    }

    /// P2-1: JSON for the `I` info overlay — the file card plus whatever EXIF the file
    /// carries. Runs on the UI thread, so it only reads metadata (never decodes pixels).
    fn info_json(&self) -> String {
        let has_image = self.current_asset.is_some();
        let file_name = match self.current_path.as_ref() {
            Some(p) => p.file_name().and_then(|n| n.to_str()).unwrap_or(""),
            None if has_image => CLIPBOARD_IMAGE_NAME,
            None => "",
        };
        let path = self
            .current_path
            .as_ref()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        let (width, height, decode_ms, format) = self
            .current_asset
            .as_ref()
            .map(|a| {
                (
                    a.width,
                    a.height,
                    a.decode_ms,
                    a.format_label.as_str().to_string(),
                )
            })
            .unwrap_or((0, 0, 0, String::new()));
        // A clipboard image has no file behind it: no EXIF, no path, no size on disk.
        let exif = match self.current_path.as_deref() {
            Some(p) => exif::read_image_exif(p),
            None => ImageExif::default(),
        };
        // No embedded ICC profile means the decoder treats the pixels as sRGB.
        let color_space = exif
            .color_space
            .clone()
            .unwrap_or_else(|| "sRGB（默认）".to_string());
        format!(
            "{{\"has_image\":{},\"file_name\":\"{}\",\"path\":\"{}\",\"folder_token\":\"{}\",\"width\":{},\"height\":{},\"file_size\":{},\"format\":\"{}\",\"color_space\":\"{}\",\"decode_ms\":{},\"is_clipboard\":{},\"exif\":{}}}",
            has_image,
            escape_js_string(file_name),
            escape_js_string(&path),
            escape_js_string(&self.folder_token()),
            width,
            height,
            self.current_file_size(),
            escape_js_string(&format),
            escape_js_string(&color_space),
            decode_ms,
            has_image && self.current_path.is_none(),
            exif.to_json()
        )
    }

    /// P2-1: answers a `request_info` by handing the JSON to the overlay. The UI toggles
    /// the panel, so pressing `I` twice closes it again.
    fn push_info_to_ui(&mut self) {
        let json = self.info_json();
        let script = format!("if(window.__glassview_info)window.__glassview_info({json});");
        self.webview.borrow_mut().exec_script(&script);
    }

    /// P2-1: starts the background decode for the filmstrip tiles the UI can see. The
    /// request window is re-derived from the folder size (`thumbs::clamp_thumb_window`),
    /// cached / in-flight paths are skipped, and everything past that happens on a worker
    /// thread — the UI thread never decodes a thumbnail.
    fn spawn_thumb_batch(&mut self, start: usize, count: usize) {
        let total = self.folder_nav.files.len();
        let (start, count) = thumbs::clamp_thumb_window(start, count, total, MAX_THUMB_BATCH);
        if count == 0 {
            return;
        }
        let token = self.folder_token();
        let mut jobs: Vec<(usize, PathBuf)> = Vec::new();
        let mut cached_items: Vec<(usize, String)> = Vec::new();
        for index in start..start + count {
            let Some(path) = self.folder_nav.files.get(index).cloned() else {
                continue;
            };
            if let Some(uri) = self.thumb_cache.get(&path).cloned() {
                // P3-2: after a reorder the strip rebuilds its tiles and asks again — a
                // cached thumbnail is answered straight away (it was skipped silently
                // before, leaving rebuilt tiles blank).
                self.touch_thumb(&path);
                cached_items.push((index, uri));
                continue;
            }
            if self.thumb_pending.contains_key(&path) {
                continue;
            }
            self.thumb_pending.insert(path.clone(), ());
            jobs.push((index, path));
        }
        if !cached_items.is_empty() {
            self.send_thumbs(&token, &cached_items);
        }
        if jobs.is_empty() {
            return;
        }
        let tx = self.thumb_tx.clone();
        let hwnd_raw = self.hwnd.0 as isize;
        for (index, path) in jobs {
            let tx = tx.clone();
            let cancel_tx = tx.clone();
            let token = token.clone();
            let cancel_path = path.clone();
            self.thumb_scheduler.submit_with_cancel(
                move || {
                    let uri = thumbs::render_thumb_png(&path, thumbs::THUMB_MAX_SIDE)
                        .ok()
                        .map(|png| {
                            format!("data:image/png;base64,{}", thumbs::base64_encode(&png))
                        });
                    let _ = tx.send(ThumbResultMsg {
                        token,
                        index,
                        path,
                        uri,
                    });
                    unsafe {
                        let _ = PostMessageW(
                            HWND(hwnd_raw as *mut _),
                            WM_APP_THUMBS_DONE,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                },
                move || {
                    let _ = cancel_tx.send(ThumbResultMsg {
                        token: String::new(),
                        index: 0,
                        path: cancel_path,
                        uri: None,
                    });
                    unsafe {
                        let _ = PostMessageW(
                            HWND(hwnd_raw as *mut _),
                            WM_APP_THUMBS_DONE,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                },
            );
        }
    }

    /// P2-1: drains finished thumbnails and hands them to the strip in one script call.
    /// Results tagged with a folder the user already left are dropped.
    fn drain_thumb_results(&mut self) {
        let token = self.folder_token();
        let mut items: Vec<(usize, String)> = Vec::new();
        while let Ok(msg) = self.thumb_rx.try_recv() {
            self.thumb_pending.remove(&msg.path);
            if msg.token != token {
                continue;
            }
            let Some(uri) = msg.uri else {
                continue;
            };
            self.insert_thumb_cache(msg.path, uri.clone());
            items.push((msg.index, uri));
        }
        if items.is_empty() {
            return;
        }
        self.send_thumbs(&token, &items);
    }

    /// P2-1 + P3-2: hands one batch of thumbnails (cached echo or freshly decoded) to
    /// the strip, stamped with the folder token they belong to.
    fn send_thumbs(&self, token: &str, items: &[(usize, String)]) {
        let token_js = escape_js_string(token);
        let entries: Vec<String> = items
            .iter()
            .map(|(index, uri)| {
                format!("{{\"index\":{index},\"uri\":\"{uri}\",\"token\":\"{token_js}\"}}")
            })
            .collect();
        let script = format!(
            "if(window.__glassview_thumbs)window.__glassview_thumbs([{}]);",
            entries.join(",")
        );
        self.webview.borrow_mut().exec_script(&script);
    }

    /// P2-1: inserts a thumbnail into the path-keyed LRU (`MAX_THUMB_CACHE` entries).
    fn insert_thumb_cache(&mut self, path: PathBuf, uri: String) {
        if self.thumb_cache.contains_key(&path) {
            self.touch_thumb(&path);
        } else {
            self.thumb_order.push(path.clone());
        }
        self.thumb_cache.insert(path, uri);
        while self.thumb_order.len() > MAX_THUMB_CACHE {
            let oldest = self.thumb_order.remove(0);
            self.thumb_cache.remove(&oldest);
        }
    }

    /// P2-1: promotes a cached thumbnail to most-recently-used.
    fn touch_thumb(&mut self, path: &Path) {
        if let Some(pos) = self.thumb_order.iter().position(|p| p == path) {
            let p = self.thumb_order.remove(pos);
            self.thumb_order.push(p);
        }
    }

    /// P2-1: `Del` / 移入回收站 entry. Only a real file open in View mode qualifies (see
    /// `can_recycle_current`: a clipboard image has no path, Annotate keeps Del for the
    /// selected annotation, an IME box or unsaved-changes dialog owns the keyboard). The
    /// file is NOT touched here: the glass confirmation dialog opens first and only
    /// `confirm_recycle` ever calls the shell.
    fn request_recycle_current(&mut self) {
        if self.pending_recycle.is_some() {
            return;
        }
        if !can_recycle_current(
            self.mode,
            self.current_path.is_some(),
            self.ime_active,
            self.pending_nav.is_some(),
        ) {
            return;
        }
        let Some(path) = self.current_path.clone() else {
            return;
        };
        // P3-2: the confirmation dialog is modal — a running slideshow pauses behind it.
        self.auto_pause_slideshow();
        self.pending_recycle = Some(path);
        self.context_menu_open = false;
        self.push_ui_state(None);
    }

    fn cancel_recycle(&mut self) {
        if self.pending_recycle.take().is_some() {
            self.push_ui_state(None);
        }
    }

    /// P2-1: the user confirmed the glass dialog: move the pinned file to the system
    /// Recycle Bin (FOF_ALLOWUNDO — never a permanent delete, see `io::recycle`), drop it
    /// from the folder list and open the neighbour that slid into its slot. An emptied
    /// folder returns to the welcome screen; the next image decodes on its worker thread.
    fn confirm_recycle(&mut self) {
        let Some(path) = self.pending_recycle.take() else {
            return;
        };
        // The pinned path must still be the picture on screen; otherwise just close the dialog.
        if self.current_path.as_ref() != Some(&path) {
            self.push_ui_state(None);
            return;
        }
        if let Err(err) = recycle::move_to_recycle_bin(self.hwnd, &path) {
            self.push_ui_state(Some(&format!("移入回收站失败: {err}")));
            return;
        }
        // P3-2: the deleted file leaves the pre-decode cache and any in-flight job for it
        // is dropped (its worker result is no longer pending → never re-cached).
        self.preload.invalidate(&path);
        eprintln!(
            "[GlassView] preload invalidated (recycle): {}",
            path.file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default()
        );
        self.thumb_cache.remove(&path);
        self.thumb_order.retain(|p| p != &path);
        self.thumb_pending.remove(&path);

        // The folder scan may not have landed yet: read the directory now so the neighbour
        // is still found instead of falling back to the welcome card.
        let next = if self.folder_nav.files.is_empty() {
            self.folder_nav = FolderNav::scan_for_with(&path, self.sort_spec());
            self.folder_nav.index = 0;
            self.folder_nav.files.first().cloned()
        } else {
            match folder_nav::next_after_delete(&mut self.folder_nav.files, &path) {
                Some(index) => {
                    self.folder_nav.index = index;
                    self.folder_nav.files.get(index).cloned()
                }
                None => None,
            }
        };
        // P3-2: the strip lost a tile and every later index shifted — bump the order token
        // so the filmstrip rebuilds and stale thumbnail batches are dropped.
        self.order_epoch = self.order_epoch.wrapping_add(1);
        self.thumb_pending.clear();
        match next {
            Some(next) => {
                self.doc.reset();
                self.mode = EditorMode::View;
                self.crop_draft = None;
                self.draft_item = None;
                self.request_open_path(next, false);
            }
            None => self.show_welcome(),
        }
        self.push_ui_state(Some("已移入回收站"));
    }

    /// P2-1: back to the welcome card once the last image of a folder is gone.
    fn show_welcome(&mut self) {
        self.close_stitch();
        self.cancel_paste_overlay(false);
        self.stitched_session = None;
        self.context_menu_tile = None;
        self.stop_anim_timer();
        // Invalidate any decode still in flight so it cannot reopen a picture behind the
        // welcome card.
        self.load_seq.bump();
        // P3-1: nothing is decoding any more, and the picker has no picture to sample.
        self.cancel_load_hint();
        self.exit_eyedropper(None);
        // P3-3: the welcome screen never shows a compare scene.
        self.clear_compare_state();
        // P3-2: no folder is open any more — the neighbour cache and any slideshow end here.
        self.preload.clear();
        self.stop_slideshow(false);
        self.order_epoch = self.order_epoch.wrapping_add(1);
        self.current_asset = None;
        self.current_path = None;
        self.current_frame_idx = 0;
        self.anim_playing = false;
        self.folder_nav = FolderNav::empty();
        self.doc.reset();
        self.mode = EditorMode::View;
        self.draft_item = None;
        self.crop_draft = None;
        self.canvas_drag = CanvasDrag::None;
        self.view = ViewTransform::default();
        self.context_menu_open = false;
        self.pending_static_save = None;
        // P2-5: drop the uploaded GPU frame too — clearing only `current_asset` left the
        // just-deleted picture painted behind the welcome card on the next render.
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.clear_image();
        }
        self.render_now();
    }

    // -----------------------------------------------------------------------------------
    // v0.3.0: original-size multi-image stitch
    // -----------------------------------------------------------------------------------

    fn stitch_descriptor(&self, entry: &StitchSourceEntry) -> String {
        format!(
            "{{\"path\":\"{}\",\"name\":\"{}\",\"width\":{},\"height\":{},\"animated\":{}}}",
            escape_js_string(&entry.path.to_string_lossy()),
            escape_js_string(
                &entry
                    .path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default()
            ),
            entry.width,
            entry.height,
            entry.is_animated
        )
    }

    fn push_stitch_ui(&mut self, message: Option<&str>) {
        let Some(state) = self.stitch.as_ref() else {
            return;
        };
        let sources = state
            .sources
            .iter()
            .map(|entry| self.stitch_descriptor(entry))
            .collect::<Vec<_>>()
            .join(",");
        let specs: Vec<StitchSource> = state
            .sources
            .iter()
            .map(|entry| StitchSource {
                width: entry.width,
                height: entry.height,
            })
            .collect();
        let (out_w, out_h, error) = match stitch::layout(&specs, state.options.direction) {
            Ok(layout) => (layout.width, layout.height, String::new()),
            Err(err) => (0, 0, err),
        };
        let toast = message
            .map(|m| format!("\"{}\"", escape_js_string(m)))
            .unwrap_or_else(|| "null".to_string());
        let script = format!(
            "if(window.__glassview_stitch_update)window.__glassview_stitch_update({{sources:[{}],direction:\"{}\",background:\"{}\",output_width:{},output_height:{},error:\"{}\",busy:{},adding:{},toast:{}}});",
            sources,
            state.options.direction.as_str(),
            state.options.background.as_str(),
            out_w,
            out_h,
            escape_js_string(&error),
            state.busy,
            state.adding,
            toast
        );
        self.webview.borrow_mut().exec_script(&script);
    }

    fn open_stitch_with_paths(&mut self, paths: Vec<PathBuf>, message: Option<&str>) {
        let probes = match stitch::probe_stitch_paths(&paths) {
            Ok(probes) => probes,
            Err(err) => {
                self.push_ui_state(Some(&format!("未找到可拼接的图片: {err}")));
                return;
            }
        };
        let entries: Vec<StitchSourceEntry> = paths
            .into_iter()
            .zip(probes)
            .map(|(path, probe)| StitchSourceEntry {
                path,
                width: probe.width,
                height: probe.height,
                is_animated: probe.animated,
                frame: None,
            })
            .collect();
        if entries.is_empty() {
            self.push_ui_state(Some("未找到可拼接的图片"));
            return;
        }
        self.stitch = Some(StitchState {
            sources: entries,
            options: StitchOptions::default(),
            busy: false,
            adding: false,
        });
        self.push_stitch_ui(message);
    }

    /// Opens the multi-image stitch dialog with the currently displayed image pinned as #1,
    /// followed by `extra_paths`, so starting stitch from an open picture never drops it.
    fn open_stitch_including_current(&mut self, extra_paths: Vec<PathBuf>) {
        let probes = match stitch::probe_stitch_paths(&extra_paths) {
            Ok(probes) => probes,
            Err(err) => {
                self.push_ui_state(Some(&format!("未找到可拼接的图片: {err}")));
                return;
            }
        };
        let mut entries: Vec<StitchSourceEntry> = Vec::with_capacity(extra_paths.len() + 1);
        if let Some(asset) = self.current_asset.as_ref() {
            let use_inline = self.current_path.is_none() || self.doc.has_edits();
            if use_inline {
                let frame = if self.doc.has_edits() {
                    export::composite_document(asset.primary_frame(), &self.doc)
                        .unwrap_or_else(|_| asset.primary_frame().clone())
                } else {
                    asset.primary_frame().clone()
                };
                entries.push(StitchSourceEntry {
                    path: PathBuf::new(),
                    width: frame.width,
                    height: frame.height,
                    is_animated: false,
                    frame: Some(Arc::new(frame)),
                });
            } else if let Some(path) = self.current_path.clone() {
                entries.push(StitchSourceEntry {
                    path,
                    width: asset.width,
                    height: asset.height,
                    is_animated: asset.is_animated(),
                    frame: None,
                });
            }
        }
        let room = stitch::MAX_STITCH_IMAGES.saturating_sub(entries.len());
        let overflow = extra_paths.len().saturating_sub(room);
        for (path, probe) in extra_paths.into_iter().zip(probes).take(room) {
            entries.push(StitchSourceEntry {
                path,
                width: probe.width,
                height: probe.height,
                is_animated: probe.animated,
                frame: None,
            });
        }
        if entries.is_empty() {
            self.push_ui_state(Some("未找到可拼接的图片"));
            return;
        }
        self.stitch = Some(StitchState {
            sources: entries,
            options: StitchOptions::default(),
            busy: false,
            adding: false,
        });
        let msg = if overflow > 0 {
            Some(format!(
                "已包含当前原图并加入新图（另有 {overflow} 张超出上限未加入）"
            ))
        } else {
            Some("已包含当前原图与所选图片".to_string())
        };
        self.push_stitch_ui(msg.as_deref());
    }

    /// Decodes a single picked image file and floats it over the currently open image so
    /// the user can drag it directly to any of the 4 edges to stitch.
    fn start_paste_overlay_from_path(&mut self, path: PathBuf) {
        let frame = match decode::decode_image_first_frame(&path) {
            Ok(frame) => frame,
            Err(err) => {
                self.push_ui_state(Some(&format!("打开拼接图片失败: {err}")));
                return;
            }
        };
        let label = format_label_for_path(&path);
        let asset = DecodedAsset {
            width: frame.width,
            height: frame.height,
            frames: vec![frame],
            format_label: label,
            decode_ms: 0,
            svg_tree: None,
            svg_raster_scale: 1.0,
        };
        self.start_paste_overlay(ClipboardImage {
            asset,
            source_path: Some(path),
        });
    }

    fn append_stitch_paths(&mut self, paths: Vec<PathBuf>) {
        let Some(state) = self.stitch.as_mut() else {
            return;
        };
        if state.busy || state.adding {
            return;
        }
        let remaining = stitch::MAX_STITCH_IMAGES.saturating_sub(state.sources.len());
        if remaining == 0 {
            self.push_stitch_ui(Some("已达到最多 20 张图片上限"));
            return;
        }
        let files: Vec<PathBuf> = paths.into_iter().filter(|p| p.is_file()).collect();
        if files.is_empty() {
            return;
        }
        let skipped_overflow = files.len().saturating_sub(remaining);
        let take: Vec<PathBuf> = files.into_iter().take(remaining).collect();
        let seq = self.stitch_seq.wrapping_add(1);
        self.stitch_seq = seq;
        if let Some(state) = self.stitch.as_mut() {
            state.adding = true;
        }
        let tx = self.stitch_add_tx.clone();
        let hwnd_raw = self.hwnd.0 as isize;
        self.push_stitch_ui(None);
        let outcome = self.stitch_add_scheduler.submit(move || {
            let mut entries = Vec::new();
            let mut skipped = skipped_overflow;
            for path in take {
                match stitch::probe_stitch_paths(std::slice::from_ref(&path)) {
                    Ok(mut probe) => {
                        let probe = probe.remove(0);
                        entries.push(StitchSourceEntry {
                            path,
                            width: probe.width,
                            height: probe.height,
                            is_animated: probe.animated,
                            frame: None,
                        });
                    }
                    Err(_) => skipped += 1,
                }
            }
            let _ = tx.send(StitchAddMsg {
                seq,
                entries,
                skipped,
                clipboard: false,
            });
            unsafe {
                let _ = PostMessageW(
                    HWND(hwnd_raw as *mut _),
                    WM_APP_STITCH_ADDED,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        });
        if outcome == crate::app::workers::SubmitOutcome::Closed {
            if let Some(state) = self.stitch.as_mut() {
                state.adding = false;
            }
        }
    }

    fn close_stitch(&mut self) {
        if self.stitch.take().is_some() {
            self.stitch_seq = self.stitch_seq.wrapping_add(1);
            self.webview.borrow_mut().exec_script(
                "if(window.__glassview_stitch_close)window.__glassview_stitch_close();",
            );
        }
    }

    fn stitch_remove(&mut self, index: usize) {
        if self
            .stitch
            .as_ref()
            .map(|s| s.busy || s.adding)
            .unwrap_or(false)
        {
            return;
        }
        let mut empty = false;
        if let Some(state) = self.stitch.as_mut() {
            if index < state.sources.len() {
                state.sources.remove(index);
            }
            empty = state.sources.is_empty();
        }
        if empty {
            self.close_stitch();
            return;
        }
        self.push_stitch_ui(None);
    }

    fn stitch_move(&mut self, index: usize, delta: isize) {
        let Some(state) = self.stitch.as_mut() else {
            return;
        };
        if state.busy || state.adding {
            return;
        }
        let len = state.sources.len();
        if len < 2 || index >= len {
            return;
        }
        let target = (index as isize + delta).clamp(0, len as isize - 1) as usize;
        if target != index {
            state.sources.swap(index, target);
        }
        self.push_stitch_ui(None);
    }

    fn stitch_set_options(&mut self, direction: StitchDirection, background: StitchBackground) {
        if let Some(state) = self.stitch.as_mut() {
            if state.busy || state.adding {
                return;
            }
            state.options.direction = direction;
            state.options.background = background;
        }
        self.push_stitch_ui(None);
    }

    fn stitch_confirm(&mut self) {
        let Some(state) = self.stitch.as_ref() else {
            return;
        };
        if state.busy || state.adding {
            return;
        }
        let paths: Vec<PathBuf> = state.sources.iter().map(|e| e.path.clone()).collect();
        let options = state.options;
        let inline_frames: Vec<Option<Arc<DecodedFrame>>> =
            state.sources.iter().map(|e| e.frame.clone()).collect();
        let specs: Vec<StitchSource> = state
            .sources
            .iter()
            .map(|e| StitchSource {
                width: e.width,
                height: e.height,
            })
            .collect();
        if let Err(err) = stitch::layout(&specs, options.direction) {
            self.push_stitch_ui(Some(&err));
            return;
        }
        if let Some(state) = self.stitch.as_mut() {
            state.busy = true;
        }
        self.stitch_seq = self.stitch_seq.wrapping_add(1);
        let seq = self.stitch_seq;
        let tx = self.stitch_tx.clone();
        let hwnd_raw = self.hwnd.0 as isize;
        self.push_stitch_ui(Some("正在生成拼接图片..."));
        let outcome = self.stitch_scheduler.submit(move || {
            let result = if paths.iter().any(|p| p.as_os_str().is_empty()) {
                stitch::stitch_sources(&paths, &inline_frames, options)
            } else {
                stitch::stitch_files(&paths, options)
            };
            let _ = tx.send(StitchResultMsg { seq, result });
            unsafe {
                let _ = PostMessageW(
                    HWND(hwnd_raw as *mut _),
                    WM_APP_STITCH_DONE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        });
        if outcome == crate::app::workers::SubmitOutcome::Closed {
            if let Some(state) = self.stitch.as_mut() {
                state.busy = false;
            }
        }
    }

    fn apply_stitch_added(&mut self, msg: StitchAddMsg) {
        if msg.seq != self.stitch_seq {
            return;
        }
        let Some(state) = self.stitch.as_mut() else {
            return;
        };
        state.adding = false;
        let room = stitch::MAX_STITCH_IMAGES.saturating_sub(state.sources.len());
        let mut entries = msg.entries;
        let overflow = entries.len().saturating_sub(room);
        entries.truncate(room);
        state.sources.extend(entries);
        let skipped = msg.skipped + overflow;
        let message = if skipped > 0 {
            Some(format!("已加入图片，另有 {skipped} 张未加入"))
        } else if msg.clipboard {
            Some("已加入剪贴板图片".to_string())
        } else {
            None
        };
        self.push_stitch_ui(message.as_deref());
    }

    fn apply_stitch_result(&mut self, msg: StitchResultMsg) {
        if msg.seq != self.stitch_seq || self.stitch.is_none() {
            return;
        }
        if let Some(state) = self.stitch.as_mut() {
            state.busy = false;
        }
        match msg.result {
            Ok(frame) => {
                self.stop_anim_timer();
                self.codec_missing = None;
                self.clear_static_save_prompt();
                self.exit_eyedropper(None);
                self.cancel_ime_silently();
                self.cancel_paste_overlay(false);
                self.stitched_session = None;
                self.stitch = None;
                self.stitch_seq = self.stitch_seq.wrapping_add(1);
                self.webview.borrow_mut().exec_script(
                    "if(window.__glassview_stitch_close)window.__glassview_stitch_close();",
                );
                self.load_seq.bump();
                self.cancel_load_hint();
                self.clear_compare_state();
                self.preload.clear();
                self.stop_slideshow(false);
                self.order_epoch = self.order_epoch.wrapping_add(1);
                if self.current_asset.is_none() {
                    self.fit_window_to_image(frame.width, frame.height);
                }
                // Attempt the GPU upload before moving the frame into `current_asset` so a
                // large stitched canvas is never cloned just to satisfy the borrow checker.
                // If the upload fails, `sync_uploaded_frame` drops the renderer and arms the
                // retry timer; `current_asset` is committed below, so the timer re-uploads
                // the stitched frame instead of the previous picture.
                let upload = self.sync_uploaded_frame(&frame);
                let asset = DecodedAsset {
                    width: frame.width,
                    height: frame.height,
                    frames: vec![frame],
                    format_label: "PNG".to_string(),
                    decode_ms: 0,
                    svg_tree: None,
                    svg_raster_scale: 1.0,
                };
                self.view = ViewTransform::default();
                self.doc.reset();
                self.mode = EditorMode::Annotate;
                self.crop_draft = None;
                self.draft_item = None;
                self.canvas_drag = CanvasDrag::None;
                self.current_frame_idx = 0;
                self.anim_playing = false;
                self.current_path = None;
                self.folder_nav = FolderNav::empty();
                self.current_asset = Some(asset);
                self.report_first_frame();
                if let Err(err) = upload {
                    self.push_ui_state(Some(&format!("拼接结果已生成，但画布上传失败: {err}")));
                    return;
                }
                self.render_now();
                self.push_ui_state(Some("已生成拼接图片，可继续标注或另存为"));
            }
            Err(err) => {
                self.push_stitch_ui(Some(&format!("拼接失败: {err}")));
            }
        }
    }

    fn adopt_saved_untitled(&mut self, dst: &Path, saved_frame: DecodedFrame) {
        self.current_path = Some(dst.to_path_buf());
        let (width, height) = (saved_frame.width, saved_frame.height);
        let label = format_label_for_path(dst);
        match self.current_asset.as_mut() {
            Some(asset) => {
                asset.width = width;
                asset.height = height;
                asset.frames = vec![saved_frame];
                asset.format_label = label;
                asset.svg_tree = None;
                asset.svg_raster_scale = 1.0;
            }
            None => {
                self.current_asset = Some(DecodedAsset {
                    width,
                    height,
                    frames: vec![saved_frame],
                    format_label: label,
                    decode_ms: 0,
                    svg_tree: None,
                    svg_raster_scale: 1.0,
                });
            }
        }
        self.folder_nav = FolderNav::empty();
        self.spawn_folder_scan(dst.to_path_buf());
    }

    fn handle_dropped_paths(&mut self, paths: Vec<PathBuf>) {
        let files: Vec<PathBuf> = paths.into_iter().filter(|p| p.is_file()).collect();
        if files.is_empty() {
            return;
        }
        if self.stitch.is_some() {
            self.append_stitch_paths(files);
            return;
        }
        if files.len() > 1 {
            if self.doc.dirty {
                self.push_ui_state(Some("当前图片有未保存修改，请先保存或放弃后再拼接"));
                return;
            }
            self.open_stitch_with_paths(files, Some("已将拖入的图片加入拼接"));
            return;
        }
        let path = files.into_iter().next().unwrap();
        self.guard_dirty_or_run(PendingNav::OpenPath {
            path,
            scan_folder: true,
            folder_index: None,
        });
    }

    fn stop_anim_timer(&self) {
        unsafe {
            let _ = KillTimer(self.hwnd, ANIM_TIMER_ID);
        }
    }

    fn schedule_anim_tick(&self) {
        if !self.anim_playing || self.mode != EditorMode::View {
            self.stop_anim_timer();
            return;
        }
        if let Some(asset) = &self.current_asset {
            if asset.is_animated() {
                let delay = asset.frames[self.current_frame_idx]
                    .delay_ms
                    .clamp(16, 5000);
                unsafe {
                    let _ = SetTimer(self.hwnd, ANIM_TIMER_ID, delay, None);
                }
            } else {
                self.stop_anim_timer();
            }
        }
    }

    fn advance_anim_frame(&mut self) {
        let Some(asset) = &self.current_asset else {
            self.stop_anim_timer();
            return;
        };
        if !asset.is_animated() || !self.anim_playing || self.mode != EditorMode::View {
            self.stop_anim_timer();
            return;
        }
        self.current_frame_idx = (self.current_frame_idx + 1) % asset.frames.len();
        let frame = asset.frames[self.current_frame_idx].clone();
        if self.upload_frame_recovering(&frame).is_ok() {
            self.render_now();
        }
        self.schedule_anim_tick();
    }

    fn schedule_svg_reraster_check(&self) {
        if self.mode != EditorMode::View {
            return;
        }
        if let Some(asset) = &self.current_asset {
            if asset.svg_tree.is_some() {
                unsafe {
                    let _ = SetTimer(self.hwnd, SVG_DEBOUNCE_TIMER_ID, 90, None);
                }
            }
        }
    }

    fn maybe_spawn_svg_reraster(&mut self) {
        let Some(asset) = &self.current_asset else {
            return;
        };
        let Some(tree) = asset.svg_tree.clone() else {
            return;
        };
        let desired_scale = (asset.svg_raster_scale * self.view.zoom).clamp(0.5, 16.0);
        let ratio = desired_scale / asset.svg_raster_scale.max(0.01);
        if (0.75..=1.25).contains(&ratio) {
            return;
        }
        let gen_id = self.load_seq.current();
        let tx = self.svg_tx.clone();
        let hwnd_raw = self.hwnd.0 as isize;
        self.svg_scheduler.submit(move || {
            if let Ok(frame) = decode::svg::rasterize_svg_tree(&tree, desired_scale) {
                let _ = tx.send(SvgRerasterMsg {
                    gen_id,
                    scale: desired_scale,
                    frame,
                });
                unsafe {
                    let _ = PostMessageW(
                        HWND(hwnd_raw as *mut _),
                        WM_APP_SVG_RERASTER_DONE,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
        });
    }

    fn apply_decoded(&mut self, msg: DecodeResultMsg) {
        // P3-1: a result whose load sequence is no longer the latest issued one belongs to
        // a picture the user already navigated away from — drop it (it also must not hide
        // the loading pill of the newer load).
        if !self.load_seq.is_current(msg.gen_id) {
            return;
        }
        // The load this sequence was waiting for finished (Ok or Err): hide the pill now.
        self.finish_load_hint(msg.gen_id);
        self.stop_anim_timer();

        match msg.result {
            Ok(asset) => {
                self.codec_missing = None;
                // P3-1: a freshly opened picture starts with the picker disarmed.
                self.exit_eyedropper(None);
                let is_first_image = self.current_asset.is_none();
                if is_first_image {
                    self.fit_window_to_image(asset.width, asset.height);
                }
                if self.upload_frame_recovering(asset.primary_frame()).is_ok() {
                    self.view = ViewTransform::default();
                    self.doc.reset();
                    self.mode = EditorMode::View;
                    self.crop_draft = None;
                    self.draft_item = None;
                    self.stitched_session = None;
                    self.context_menu_tile = None;
                    self.current_frame_idx = 0;
                    self.anim_playing = asset.is_animated();
                    self.current_path = Some(msg.path.clone());
                    self.insert_cache(msg.path, asset.clone());
                    self.current_asset = Some(asset);
                    self.render_now();
                    self.schedule_anim_tick();

                    self.report_first_frame();
                    self.push_ui_state(None);
                    self.trigger_adjacent_preload();
                }
            }
            Err(DecodeError::MissingSystemCodec {
                format, store_uri, ..
            }) => {
                let text = format!("系统尚未安装 {format} 官方解码扩展");
                self.codec_missing = Some((text, store_uri));
                self.push_ui_state(None);
            }
            Err(DecodeError::Failed(err)) => {
                self.push_ui_state(Some(&format!("无法打开图片: {err}")));
            }
        }
    }

    /// Bench log + deferred WebView mount, run once when the first image (file or clipboard
    /// paste) reaches the canvas.
    fn report_first_frame(&mut self) {
        if self.first_frame_reported {
            return;
        }
        self.first_frame_reported = true;
        let elapsed = self.startup_instant.elapsed().as_millis();
        if self.bench_mode {
            println!(
                "[GlassView Bench] First frame presented in {} ms (decode: {} ms)",
                elapsed,
                self.current_asset
                    .as_ref()
                    .map(|i| i.decode_ms)
                    .unwrap_or(0)
            );
        }
        if !self.webview_mounted {
            unsafe {
                let _ = PostMessageW(self.hwnd, WM_APP_MOUNT_WEBVIEW, WPARAM(0), LPARAM(0));
            }
        }
    }

    /// P1-1: shows an image that only exists in memory (read from the clipboard). It has no
    /// backing file (current_path stays None), so the meta pill shows the clipboard name, the
    /// folder navigation is cleared, and perform_save routes Ctrl+S to the Save-As dialog.
    /// When the paste happens while annotating, the new picture opens straight in Annotate
    /// mode with a clean document so the user can start marking it up immediately.
    fn apply_clipboard_image(&mut self, asset: DecodedAsset) {
        self.stop_anim_timer();
        self.codec_missing = None;
        self.stitched_session = None;
        self.context_menu_tile = None;
        // P2-3: a pasted picture supersedes any pending static-rasterization dialog.
        self.clear_static_save_prompt();
        // Invalidate any in-flight file decode so a slow background decode can't overwrite
        // the freshly pasted picture when it lands.
        self.load_seq.bump();
        // P3-1: the pasted picture is here — no decode is pending, and the picker leaves.
        self.cancel_load_hint();
        self.exit_eyedropper(None);
        // P3-3: a pasted picture replaces the compare canvas.
        self.clear_compare_state();
        // P3-2: a pasted picture has no folder behind it — drop the neighbour cache and
        // stop any slideshow (there is no folder to advance through any more).
        self.preload.clear();
        self.stop_slideshow(false);
        self.order_epoch = self.order_epoch.wrapping_add(1);
        let keep_annotate = self.mode == EditorMode::Annotate && self.current_asset.is_some();
        self.cancel_ime_silently();
        if self.current_asset.is_none() {
            self.fit_window_to_image(asset.width, asset.height);
        }
        if self.upload_frame_recovering(asset.primary_frame()).is_err() {
            self.push_ui_state(Some("粘贴失败: 无法将图片上传到画布"));
            return;
        }
        self.view = ViewTransform::default();
        self.doc.reset();
        self.mode = if keep_annotate {
            EditorMode::Annotate
        } else {
            EditorMode::View
        };
        self.crop_draft = None;
        self.draft_item = None;
        self.canvas_drag = CanvasDrag::None;
        self.current_frame_idx = 0;
        self.anim_playing = false;
        self.current_path = None;
        self.folder_nav = FolderNav::empty();
        self.current_asset = Some(asset);
        self.render_now();
        self.report_first_frame();
        self.push_ui_state(Some(if keep_annotate {
            "已粘贴剪贴板图片，可直接标注"
        } else {
            "已粘贴剪贴板图片"
        }));
    }

    /// P1-1: Ctrl+V entry point (native WM_KEYDOWN and the WebView's own keydown bridge).
    /// When a picture is already open on the canvas, Ctrl+V floats the newly pasted image
    /// on top so the user can drag it to any of the 4 edges to stitch at original resolution
    /// (or click "替换为新图" to replace). On the welcome screen, Ctrl+V opens the pasted
    /// image directly as before.
    fn paste_from_clipboard(&mut self) {
        if self.stitch.is_some() {
            self.paste_stitch_from_clipboard();
            return;
        }
        match clipboard::paste_image_from_clipboard(self.hwnd) {
            Ok(img) => {
                if self.current_asset.is_some() {
                    self.start_paste_overlay(img);
                } else {
                    self.guard_dirty_or_run(PendingNav::PasteClipboard(Box::new(img)));
                }
            }
            Err(ClipboardError::Empty) => self.push_ui_state(Some("剪贴板中没有图片")),
            Err(ClipboardError::Failed(e)) => self.push_ui_state(Some(&format!("粘贴失败: {e}"))),
        }
    }

    // -----------------------------------------------------------------------------------
    // Interactive floating paste overlay & 4-edge drag-to-stitch animation
    // -----------------------------------------------------------------------------------

    fn paste_overlay_bounds(&self, ov: &PasteOverlayState) -> (RectF, RectF) {
        let (bw, bh) = self
            .current_asset
            .as_ref()
            .map(|a| (a.width as f32, a.height as f32))
            .unwrap_or((1.0, 1.0));
        let base = RectF {
            x: 0.0,
            y: 0.0,
            w: bw,
            h: bh,
        };
        let ow = ov.asset.width as f32;
        let oh = ov.asset.height as f32;
        let overlay_rect = RectF {
            x: ov.x,
            y: ov.y,
            w: ow,
            h: oh,
        };
        (base, overlay_rect)
    }

    fn paste_overlay_target_camera(
        &self,
        base_w: f32,
        base_h: f32,
        ov_w: f32,
        ov_h: f32,
        edge: Option<StitchEdge>,
        commit_fit: bool,
    ) -> (f32, f32, f32) {
        let base = RectF {
            x: 0.0,
            y: 0.0,
            w: base_w,
            h: base_h,
        };
        let bounds = if let Some(edge) = edge {
            if let Ok(plan) = stitch::plan_edge_stitch(
                StitchSource {
                    width: base_w.round().max(1.0) as u32,
                    height: base_h.round().max(1.0) as u32,
                },
                StitchSource {
                    width: ov_w.round().max(1.0) as u32,
                    height: ov_h.round().max(1.0) as u32,
                },
                edge,
            ) {
                let dock = RectF {
                    x: plan.new_pos_in_base.0,
                    y: plan.new_pos_in_base.1,
                    w: ov_w,
                    h: ov_h,
                };
                union_rect(base, dock)
            } else {
                base
            }
        } else {
            let (ox, oy) = initial_paste_overlay_pos(base_w, base_h, ov_w, ov_h);
            let floated = RectF {
                x: ox,
                y: oy,
                w: ov_w,
                h: ov_h,
            };
            union_rect(base, floated)
        };
        let pad = if commit_fit {
            1.0
        } else if edge.is_some() {
            0.84
        } else {
            0.70
        };
        self.renderer
            .as_ref()
            .map(|r| r.compute_camera_for_bounds(bounds, pad))
            .unwrap_or((self.view.zoom, self.view.pan_x, self.view.pan_y))
    }

    fn start_paste_overlay(&mut self, img: ClipboardImage) {
        if self.current_asset.is_none() {
            self.guard_dirty_or_run(PendingNav::PasteClipboard(Box::new(img)));
            return;
        }
        // Leave transient view tools so the pasted overlay interacts cleanly on the canvas.
        self.exit_eyedropper(None);
        if self.compare.is_some() {
            self.exit_compare(false);
        }
        self.stop_slideshow(false);
        self.cancel_ime_silently();
        if self.mode == EditorMode::Crop {
            self.crop_draft = None;
            self.mode = EditorMode::View;
        }

        // If the current image has a non-identity rotation, flip, or non-destructive crop,
        // bake that visible geometry into the base frame first so the newly pasted upright
        // image stitches cleanly onto what the user actually sees on screen.
        if self.doc.rotation_quarter != 0 || self.doc.flip_h || self.doc.crop.is_some() {
            let base_frame = self.current_frame().cloned();
            if let Some(frame) = base_frame {
                let mut geom_doc = AnnotationDocument::default();
                geom_doc.crop = self.doc.crop;
                geom_doc.flip_h = self.doc.flip_h;
                geom_doc.rotation_quarter = self.doc.rotation_quarter;
                if let Ok(baked) = export::composite_document(&frame, &geom_doc) {
                    if self.upload_frame_recovering(&baked).is_ok() {
                        let (bw, bh) = (baked.width, baked.height);
                        self.current_asset = Some(DecodedAsset {
                            width: bw,
                            height: bh,
                            frames: vec![baked],
                            format_label: "PNG".to_string(),
                            decode_ms: 0,
                            svg_tree: None,
                            svg_raster_scale: 1.0,
                        });
                        self.doc.crop = None;
                        self.doc.flip_h = false;
                        self.doc.rotation_quarter = 0;
                        self.doc.items.clear();
                        self.doc.selected_id = None;
                        self.doc.unsaved_canvas = true;
                        self.doc.dirty = true;
                        self.current_path = None;
                        self.folder_nav = FolderNav::empty();
                        self.stitched_session = None;
                    }
                }
            }
        }

        let Some(base_asset) = self.current_asset.as_ref() else {
            return;
        };
        let bw = base_asset.width as f32;
        let bh = base_asset.height as f32;
        let ow = img.asset.width as f32;
        let oh = img.asset.height as f32;

        // Upload floating image texture to the GPU (with device-loss recovery).
        let upload_ok = match self.renderer.as_mut() {
            Some(renderer) => match renderer.upload_paste_overlay(img.asset.primary_frame()) {
                Ok(()) => true,
                Err(_) => {
                    if let Some(kind) = renderer.take_pending_device_loss() {
                        self.rebuild_renderer(kind)
                            && self
                                .renderer
                                .as_mut()
                                .map(|r| r.upload_paste_overlay(img.asset.primary_frame()).is_ok())
                                .unwrap_or(false)
                    } else {
                        false
                    }
                }
            },
            None => false,
        };
        if !upload_ok {
            self.push_ui_state(Some("粘贴失败: 无法上传悬浮图片到画布"));
            return;
        }

        // Capture resolved starting camera so zoom-out eases smoothly from the current view.
        let saved_view = self.view;
        if self.view.fit_mode {
            if let Some(r) = self.renderer.as_ref() {
                self.view.zoom = r.compute_fit_zoom(&self.doc, self.mode);
                self.view.pan_x = 0.0;
                self.view.pan_y = 0.0;
            }
        }
        self.view.fit_mode = false;

        let target_camera = self.paste_overlay_target_camera(bw, bh, ow, oh, None, false);
        let (init_x, init_y) = initial_paste_overlay_pos(bw, bh, ow, oh);
        let now = Instant::now();
        self.paste_stitch_seq = self.paste_stitch_seq.wrapping_add(1);
        self.paste_overlay = Some(PasteOverlayState {
            asset: img.asset,
            source_path: img.source_path,
            x: init_x,
            y: init_y,
            hovered_edge: None,
            visual_edge: None,
            dock_alpha: 0.0,
            started_at: now,
            last_tick: now,
            target_camera,
            saved_view,
            restore: None,
            commit: None,
        });
        self.canvas_drag = CanvasDrag::None;
        unsafe {
            let _ = SetTimer(self.hwnd, PASTE_ANIM_TIMER_ID, PASTE_ANIM_INTERVAL_MS, None);
        }
        self.sync_paste_overlay_renderer();
        self.render_now();
        self.push_paste_overlay_ui();
        self.push_ui_state(None);
        self.refresh_cursor_at_pointer();
    }

    fn cancel_paste_overlay(&mut self, restore_view: bool) {
        let Some(ov) = self.paste_overlay.take() else {
            return;
        };
        self.paste_stitch_seq = self.paste_stitch_seq.wrapping_add(1);
        unsafe {
            let _ = KillTimer(self.hwnd, PASTE_ANIM_TIMER_ID);
        }
        if matches!(self.canvas_drag, CanvasDrag::PasteDrag { .. }) {
            self.canvas_drag = CanvasDrag::None;
            unsafe {
                let _ = ReleaseCapture();
            }
        }
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.clear_paste_overlay();
        }
        if restore_view {
            if let Some(restore) = ov.restore {
                let _ = self.upload_frame_recovering(restore.canvas_asset.primary_frame());
                self.current_asset = Some(restore.canvas_asset);
                self.stitched_session = Some(restore.session);
                self.doc = restore.doc;
                self.view = restore.view;
            } else {
                self.view = ov.saved_view;
            }
        }
        self.webview.borrow_mut().exec_script(
            "if(window.__glassview_paste_overlay)window.__glassview_paste_overlay({active:false});",
        );
        if restore_view {
            self.render_now();
            self.push_ui_state(None);
            self.refresh_cursor_at_pointer();
        }
    }

    fn replace_with_paste_overlay(&mut self) {
        let Some(ov) = self.paste_overlay.take() else {
            return;
        };
        self.paste_stitch_seq = self.paste_stitch_seq.wrapping_add(1);
        unsafe {
            let _ = KillTimer(self.hwnd, PASTE_ANIM_TIMER_ID);
        }
        if matches!(self.canvas_drag, CanvasDrag::PasteDrag { .. }) {
            self.canvas_drag = CanvasDrag::None;
            unsafe {
                let _ = ReleaseCapture();
            }
        }
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.clear_paste_overlay();
        }
        self.webview.borrow_mut().exec_script(
            "if(window.__glassview_paste_overlay)window.__glassview_paste_overlay({active:false});",
        );
        let img = ClipboardImage {
            asset: ov.asset,
            source_path: ov.source_path,
        };
        self.guard_dirty_or_run(PendingNav::PasteClipboard(Box::new(img)));
    }

    fn sync_paste_overlay_renderer(&mut self) {
        let Some(base_asset) = self.current_asset.as_ref() else {
            return;
        };
        let bw = base_asset.width;
        let bh = base_asset.height;
        let dragging = matches!(self.canvas_drag, CanvasDrag::PasteDrag { .. });
        let spec = self.paste_overlay.as_ref().map(|ov| {
            let active_edge = ov
                .commit
                .as_ref()
                .map(|c| c.edge)
                .or(ov.hovered_edge)
                .or(ov.visual_edge);
            let dock_rect = active_edge.and_then(|edge| {
                stitch::plan_edge_stitch(
                    StitchSource {
                        width: bw,
                        height: bh,
                    },
                    StitchSource {
                        width: ov.asset.width,
                        height: ov.asset.height,
                    },
                    edge,
                )
                .ok()
                .map(|plan| RectF {
                    x: plan.new_pos_in_base.0,
                    y: plan.new_pos_in_base.1,
                    w: ov.asset.width as f32,
                    h: ov.asset.height as f32,
                })
            });
            let (elevation, merge_pulse) = if let Some(commit) = &ov.commit {
                let t = (commit.started_at.elapsed().as_secs_f32() * 1000.0 / commit.duration_ms)
                    .clamp(0.0, 1.0);
                let ease = 1.0 - (1.0 - t).powi(3);
                let pulse = if t > 0.30 {
                    ((t - 0.30) / 0.70).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                ((1.0 - ease).max(0.0), pulse)
            } else {
                let intro = (ov.started_at.elapsed().as_secs_f32() / 0.18).clamp(0.0, 1.0);
                let elev = 1.0 - (1.0 - intro).powi(3);
                (elev, 0.0)
            };
            PasteOverlayRender {
                x: ov.x,
                y: ov.y,
                elevation,
                hovered_edge: active_edge,
                dock_rect,
                dock_alpha: if ov.commit.is_some() {
                    (1.0 - merge_pulse).max(0.0)
                } else {
                    ov.dock_alpha
                },
                merge_pulse,
                phase_sec: ov.started_at.elapsed().as_secs_f32(),
                dragging,
            }
        });
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.set_paste_overlay(spec);
        }
    }

    fn push_paste_overlay_ui(&mut self) {
        let Some(ov) = self.paste_overlay.as_ref() else {
            self.webview.borrow_mut().exec_script(
                "if(window.__glassview_paste_overlay)window.__glassview_paste_overlay({active:false});",
            );
            return;
        };
        let (bw, bh) = self
            .current_asset
            .as_ref()
            .map(|a| (a.width, a.height))
            .unwrap_or((0, 0));
        let edge = ov.commit.as_ref().map(|c| c.edge).or(ov.hovered_edge);
        let (edge_str, text) = if let Some(edge) = edge {
            let dims = stitch::plan_edge_stitch(
                StitchSource {
                    width: bw,
                    height: bh,
                },
                StitchSource {
                    width: ov.asset.width,
                    height: ov.asset.height,
                },
                edge,
            )
            .map(|p| format!(" · {} × {}", p.output_width, p.output_height))
            .unwrap_or_default();
            let verb = if ov.commit.is_some() {
                "正在拼接到"
            } else {
                "松开拼接到"
            };
            (edge.as_str(), format!("{verb}{}{dims}", edge.label_zh()))
        } else {
            ("", "拖动新图到原图上下左右边缘拼接".to_string())
        };
        let script = format!(
            "if(window.__glassview_paste_overlay)window.__glassview_paste_overlay({{active:true,edge:\"{}\",text:\"{}\"}});",
            edge_str,
            escape_js_string(&text)
        );
        self.webview.borrow_mut().exec_script(&script);
    }

    fn update_paste_overlay_hover(&mut self) {
        let Some(base_asset) = self.current_asset.as_ref() else {
            return;
        };
        let bw = base_asset.width as f32;
        let bh = base_asset.height as f32;
        let zoom = self.view.zoom;
        let (changed, new_edge, ow, oh) = {
            let Some(ov) = self.paste_overlay.as_mut() else {
                return;
            };
            if ov.commit.is_some() {
                return;
            }
            let ow = ov.asset.width as f32;
            let oh = ov.asset.height as f32;
            let next_edge =
                stitch::detect_stitch_edge(bw, bh, ov.x, ov.y, ow, oh, zoom, ov.hovered_edge);
            let changed = next_edge != ov.hovered_edge;
            ov.hovered_edge = next_edge;
            if let Some(e) = next_edge {
                ov.visual_edge = Some(e);
            }
            (changed, next_edge, ow, oh)
        };
        if changed {
            let target_cam = self.paste_overlay_target_camera(bw, bh, ow, oh, new_edge, false);
            if let Some(ov) = self.paste_overlay.as_mut() {
                ov.target_camera = target_cam;
            }
            self.push_paste_overlay_ui();
        }
    }

    fn begin_paste_stitch_commit(&mut self, edge: StitchEdge) {
        let Some(base_frame) = self.current_frame().cloned() else {
            return;
        };
        let Some(ov) = self.paste_overlay.as_ref() else {
            return;
        };
        if ov.commit.is_some() {
            return;
        }
        let pasted_frame = ov.asset.primary_frame().clone();
        let plan = match stitch::plan_edge_stitch(
            StitchSource {
                width: base_frame.width,
                height: base_frame.height,
            },
            StitchSource {
                width: pasted_frame.width,
                height: pasted_frame.height,
            },
            edge,
        ) {
            Ok(plan) => plan,
            Err(err) => {
                self.push_ui_state(Some(&format!("无法拼接: {err}")));
                return;
            }
        };
        let target_camera = self.paste_overlay_target_camera(
            base_frame.width as f32,
            base_frame.height as f32,
            pasted_frame.width as f32,
            pasted_frame.height as f32,
            Some(edge),
            true,
        );
        self.paste_stitch_seq = self.paste_stitch_seq.wrapping_add(1);
        let seq = self.paste_stitch_seq;
        let bg = if frame_has_any_alpha(&base_frame) || frame_has_any_alpha(&pasted_frame) {
            StitchBackground::Transparent
        } else {
            StitchBackground::White
        };
        let base_arc = Arc::new(base_frame);
        let pasted_arc = Arc::new(pasted_frame);
        let base_for_worker = base_arc.clone();
        let pasted_for_worker = pasted_arc.clone();
        let pasted_source_path = ov.source_path.clone();
        let tx = self.paste_stitch_tx.clone();
        let hwnd_raw = self.hwnd.0 as isize;
        let outcome = self.stitch_scheduler.submit(move || {
            let result =
                stitch::compose_edge_stitch(&base_for_worker, &pasted_for_worker, edge, bg)
                    .map(|(f, _)| f);
            let _ = tx.send(PasteStitchResultMsg { seq, result });
            unsafe {
                let _ = PostMessageW(
                    HWND(hwnd_raw as *mut _),
                    WM_APP_PASTE_STITCH_DONE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        });
        if outcome == crate::app::workers::SubmitOutcome::Closed {
            self.push_ui_state(Some("拼接失败: 后台任务队列已关闭"));
            return;
        }
        if let Some(ov) = self.paste_overlay.as_mut() {
            ov.hovered_edge = Some(edge);
            ov.visual_edge = Some(edge);
            ov.target_camera = target_camera;
            ov.commit = Some(PasteCommitAnim {
                edge,
                plan,
                base_frame: base_arc,
                pasted_frame: pasted_arc,
                pasted_source_path,
                background: bg,
                start_pos: (ov.x, ov.y),
                target_pos: plan.new_pos_in_base,
                start_camera: (self.view.zoom, self.view.pan_x, self.view.pan_y),
                target_camera,
                started_at: Instant::now(),
                duration_ms: 260.0,
                seq,
                composed_frame: None,
                error: None,
            });
        }
        self.push_paste_overlay_ui();
        self.sync_paste_overlay_renderer();
        self.render_now();
    }

    fn apply_paste_stitch_result(&mut self, msg: PasteStitchResultMsg) {
        let mut ready_to_finish = false;
        let mut failed_err: Option<String> = None;
        if let Some(ov) = self.paste_overlay.as_mut() {
            if let Some(commit) = ov.commit.as_mut() {
                if commit.seq != msg.seq {
                    return;
                }
                match msg.result {
                    Ok(frame) => {
                        commit.composed_frame = Some(frame);
                        let elapsed = commit.started_at.elapsed().as_secs_f32() * 1000.0;
                        if elapsed >= commit.duration_ms {
                            ready_to_finish = true;
                        }
                    }
                    Err(err) => {
                        commit.error = Some(err.clone());
                        failed_err = Some(err);
                    }
                }
            }
        }
        if let Some(err) = failed_err {
            if let Some(ov) = self.paste_overlay.as_mut() {
                ov.commit = None;
            }
            self.push_paste_overlay_ui();
            self.push_ui_state(Some(&format!("拼接失败: {err}")));
            return;
        }
        if ready_to_finish {
            self.finish_paste_stitch_commit();
        }
    }

    fn clear_long_press_ring(&mut self) {
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.set_long_press_ring(None);
        }
    }

    fn hit_test_stitched_tile(&self, screen_x: i32, screen_y: i32) -> Option<usize> {
        let session = self.stitched_session.as_ref()?;
        if session.tiles.len() < 2
            || self.paste_overlay.is_some()
            || self.compare.is_some()
            || self.eyedropper
            || self.doc.rotation_quarter != 0
            || self.doc.flip_h
            || self.doc.crop.is_some()
        {
            return None;
        }
        let pt = self.renderer.as_ref()?.screen_to_image(
            screen_x as f32,
            screen_y as f32,
            &self.view,
            &self.doc,
            self.mode,
        );
        session
            .tiles
            .iter()
            .enumerate()
            .rev()
            .find(|(_, tile)| tile.rect.contains(pt, 0.0))
            .map(|(idx, _)| idx)
    }

    /// Detaches tile `tile_index` from the current stitched canvas back into an interactive
    /// floating paste overlay at its exact previous screen position (0px jump), so the user
    /// can drag it onto any other edge to re-stitch — or press Esc/Cancel to restore.
    fn detach_stitched_tile(&mut self, tile_index: usize, hold_drag_screen: Option<(i32, i32)>) {
        let Some(session) = self.stitched_session.clone() else {
            return;
        };
        if session.tiles.len() < 2 || tile_index >= session.tiles.len() {
            return;
        }
        let Some(old_asset) = self.current_asset.clone() else {
            return;
        };
        self.clear_long_press_ring();

        // Capture resolved camera before modifying the canvas so we can preserve screen coords.
        let mut resolved_view = self.view;
        if resolved_view.fit_mode {
            if let Some(r) = self.renderer.as_ref() {
                resolved_view.zoom = r.compute_fit_zoom(&self.doc, self.mode);
                resolved_view.pan_x = 0.0;
                resolved_view.pan_y = 0.0;
            }
        }
        let restore = ReStitchRestore {
            canvas_asset: old_asset.clone(),
            session: session.clone(),
            doc: self.doc.clone(),
            view: self.view,
        };

        let mut remaining_tiles = session.tiles.clone();
        let lifted = remaining_tiles.remove(tile_index);

        let (rem_frame, origin_x, origin_y, next_session) = if remaining_tiles.len() == 1 {
            let only = &remaining_tiles[0];
            (only.frame.as_ref().clone(), only.rect.x, only.rect.y, None)
        } else {
            let specs: Vec<(&DecodedFrame, i32, i32)> = remaining_tiles
                .iter()
                .map(|t| {
                    (
                        t.frame.as_ref(),
                        t.rect.x.round() as i32,
                        t.rect.y.round() as i32,
                    )
                })
                .collect();
            let Ok((composed, ox, oy)) =
                stitch::compose_positioned_tiles(&specs, session.background)
            else {
                self.push_ui_state(Some("拆分图块失败"));
                return;
            };
            for t in &mut remaining_tiles {
                t.rect.x -= ox as f32;
                t.rect.y -= oy as f32;
            }
            (
                composed,
                ox as f32,
                oy as f32,
                Some(StitchedSession {
                    tiles: remaining_tiles,
                    background: session.background,
                }),
            )
        };

        let rem_w = rem_frame.width;
        let rem_h = rem_frame.height;
        if self.upload_frame_recovering(&rem_frame).is_err() {
            self.push_ui_state(Some("重新拼接失败: 无法更新画布"));
            return;
        }
        let lifted_frame = lifted.frame.as_ref().clone();
        let upload_ok = match self.renderer.as_mut() {
            Some(renderer) => renderer.upload_paste_overlay(&lifted_frame).is_ok(),
            None => false,
        };
        if !upload_ok {
            let _ = self.upload_frame_recovering(old_asset.primary_frame());
            self.push_ui_state(Some("重新拼接失败: 无法上传悬浮图块"));
            return;
        }

        // Exact zero-jump camera handoff: shift pan so the remaining base stays at the
        // identical screen coordinates it occupied inside the stitched canvas.
        let (new_pan_x, new_pan_y) = restitch_zero_jump_pan(
            old_asset.width as f32,
            old_asset.height as f32,
            origin_x,
            origin_y,
            rem_w as f32,
            rem_h as f32,
            resolved_view.zoom,
            resolved_view.pan_x,
            resolved_view.pan_y,
        );
        self.view = ViewTransform {
            zoom: resolved_view.zoom,
            fit_mode: false,
            pan_x: new_pan_x,
            pan_y: new_pan_y,
        };
        self.doc.shift_for_canvas_offset(-origin_x, -origin_y);
        self.stitched_session = next_session;
        self.current_asset = Some(DecodedAsset {
            width: rem_w,
            height: rem_h,
            frames: vec![rem_frame],
            format_label: "PNG".to_string(),
            decode_ms: 0,
            svg_tree: None,
            svg_raster_scale: 1.0,
        });

        let lifted_w = lifted_frame.width;
        let lifted_h = lifted_frame.height;
        let lifted_x = lifted.rect.x - origin_x;
        let lifted_y = lifted.rect.y - origin_y;
        let lifted_asset = DecodedAsset {
            width: lifted_w,
            height: lifted_h,
            frames: vec![lifted_frame],
            format_label: "PNG".to_string(),
            decode_ms: 0,
            svg_tree: None,
            svg_raster_scale: 1.0,
        };
        let bounds = union_rect(
            RectF {
                x: 0.0,
                y: 0.0,
                w: rem_w as f32,
                h: rem_h as f32,
            },
            RectF {
                x: lifted_x,
                y: lifted_y,
                w: lifted_w as f32,
                h: lifted_h as f32,
            },
        );
        let target_camera = self
            .renderer
            .as_ref()
            .map(|r| r.compute_camera_for_bounds(bounds, 0.78))
            .unwrap_or((self.view.zoom, self.view.pan_x, self.view.pan_y));
        let now = Instant::now();
        self.paste_stitch_seq = self.paste_stitch_seq.wrapping_add(1);
        self.paste_overlay = Some(PasteOverlayState {
            asset: lifted_asset,
            source_path: lifted.source_path,
            x: lifted_x,
            y: lifted_y,
            hovered_edge: None,
            visual_edge: None,
            dock_alpha: 0.0,
            started_at: now,
            last_tick: now,
            target_camera,
            saved_view: resolved_view,
            restore: Some(restore),
            commit: None,
        });

        if let Some((sx, sy)) = hold_drag_screen {
            if let Some(pt) = self
                .renderer
                .as_ref()
                .map(|r| r.screen_to_image(sx as f32, sy as f32, &self.view, &self.doc, self.mode))
            {
                self.last_mouse = POINT { x: sx, y: sy };
                self.canvas_drag = CanvasDrag::PasteDrag {
                    grab_offset: PointF {
                        x: pt.x - lifted_x,
                        y: pt.y - lifted_y,
                    },
                };
                unsafe {
                    SetCapture(self.hwnd);
                }
            }
        } else {
            self.canvas_drag = CanvasDrag::None;
        }

        unsafe {
            let _ = SetTimer(self.hwnd, PASTE_ANIM_TIMER_ID, PASTE_ANIM_INTERVAL_MS, None);
        }
        self.sync_paste_overlay_renderer();
        self.render_now();
        self.push_paste_overlay_ui();
        self.push_ui_state(None);
        self.refresh_cursor_at_pointer();
    }

    fn on_paste_anim_tick(&mut self) {
        if let CanvasDrag::StitchHold {
            tile_index,
            start_screen,
            started_at,
        } = self.canvas_drag
        {
            let elapsed_ms = started_at.elapsed().as_secs_f32() * 1000.0;
            if elapsed_ms >= LONG_PRESS_DETACH_MS {
                self.detach_stitched_tile(tile_index, Some(start_screen));
            } else if elapsed_ms >= LONG_PRESS_RING_DELAY_MS {
                let progress = ((elapsed_ms - LONG_PRESS_RING_DELAY_MS)
                    / (LONG_PRESS_DETACH_MS - LONG_PRESS_RING_DELAY_MS))
                    .clamp(0.0, 1.0);
                if let Some(renderer) = self.renderer.as_mut() {
                    renderer.set_long_press_ring(Some(LongPressRingRender {
                        screen_x: start_screen.0 as f32,
                        screen_y: start_screen.1 as f32,
                        progress,
                    }));
                }
                self.render_now();
            }
            return;
        }
        let Some(ov) = self.paste_overlay.as_mut() else {
            unsafe {
                let _ = KillTimer(self.hwnd, PASTE_ANIM_TIMER_ID);
            }
            return;
        };
        let now = Instant::now();
        let dt = (now.duration_since(ov.last_tick).as_secs_f32()).clamp(0.001, 0.05);
        ov.last_tick = now;

        let mut finish_commit = false;
        if let Some(commit) = ov.commit.as_ref() {
            let t = (commit.started_at.elapsed().as_secs_f32() * 1000.0 / commit.duration_ms)
                .clamp(0.0, 1.0);
            let ease = 1.0 - (1.0 - t).powi(3);
            ov.x = commit.start_pos.0 + (commit.target_pos.0 - commit.start_pos.0) * ease;
            ov.y = commit.start_pos.1 + (commit.target_pos.1 - commit.start_pos.1) * ease;
            self.view.fit_mode = false;
            self.view.zoom =
                commit.start_camera.0 + (commit.target_camera.0 - commit.start_camera.0) * ease;
            self.view.pan_x =
                commit.start_camera.1 + (commit.target_camera.1 - commit.start_camera.1) * ease;
            self.view.pan_y =
                commit.start_camera.2 + (commit.target_camera.2 - commit.start_camera.2) * ease;
            if t >= 1.0 && commit.composed_frame.is_some() {
                finish_commit = true;
            }
        } else {
            // Smooth exponential damping for camera zoom/pan and dock zone alpha.
            let k = 1.0 - (-12.0 * dt).exp();
            let target = ov.target_camera;
            self.view.fit_mode = false;
            self.view.zoom += (target.0 - self.view.zoom) * k;
            self.view.pan_x += (target.1 - self.view.pan_x) * k;
            self.view.pan_y += (target.2 - self.view.pan_y) * k;

            let target_alpha = if ov.hovered_edge.is_some() { 1.0 } else { 0.0 };
            ov.dock_alpha += (target_alpha - ov.dock_alpha) * (1.0 - (-16.0 * dt).exp());
            if ov.hovered_edge.is_none() && ov.dock_alpha < 0.01 {
                ov.dock_alpha = 0.0;
                ov.visual_edge = None;
            }
        }

        if finish_commit {
            self.finish_paste_stitch_commit();
            return;
        }

        // While dragging during a live camera zoom/pan ease, keep the dragged floating
        // image locked right under the pointer so it never drifts away from the cursor.
        if let CanvasDrag::PasteDrag { grab_offset } = self.canvas_drag {
            if let Some(pt) = self.renderer.as_ref().map(|r| {
                r.screen_to_image(
                    self.last_mouse.x as f32,
                    self.last_mouse.y as f32,
                    &self.view,
                    &self.doc,
                    self.mode,
                )
            }) {
                if let Some(ov) = self.paste_overlay.as_mut() {
                    if ov.commit.is_none() {
                        ov.x = pt.x - grab_offset.x;
                        ov.y = pt.y - grab_offset.y;
                    }
                }
                self.update_paste_overlay_hover();
            }
        }

        self.sync_paste_overlay_renderer();
        self.render_now();
    }

    fn finish_paste_stitch_commit(&mut self) {
        let Some(mut ov) = self.paste_overlay.take() else {
            return;
        };
        unsafe {
            let _ = KillTimer(self.hwnd, PASTE_ANIM_TIMER_ID);
        }
        let Some(mut commit) = ov.commit.take() else {
            return;
        };
        let Some(frame) = commit.composed_frame.take() else {
            return;
        };
        let out_w = frame.width;
        let out_h = frame.height;
        let edge = commit.edge;
        let plan = commit.plan;
        let base_frame_arc = commit.base_frame;
        let pasted_frame_arc = commit.pasted_frame;
        let pasted_source_path = commit.pasted_source_path;
        let bg = commit.background;

        // Maintain individual tile records so any tile on the stitched canvas can be
        // detached later via long-press or right-click "重新拼接此图" and re-docked!
        let new_tile = StitchedTile {
            rect: RectF {
                x: plan.new_offset.0 as f32,
                y: plan.new_offset.1 as f32,
                w: pasted_frame_arc.width as f32,
                h: pasted_frame_arc.height as f32,
            },
            frame: pasted_frame_arc,
            source_path: pasted_source_path,
        };
        let next_session = if let Some(mut prev) = self.stitched_session.take() {
            for t in &mut prev.tiles {
                t.rect.x += plan.base_offset.0 as f32;
                t.rect.y += plan.base_offset.1 as f32;
            }
            prev.tiles.push(new_tile);
            prev.background = bg;
            prev
        } else {
            let base_tile = StitchedTile {
                rect: RectF {
                    x: plan.base_offset.0 as f32,
                    y: plan.base_offset.1 as f32,
                    w: base_frame_arc.width as f32,
                    h: base_frame_arc.height as f32,
                },
                frame: base_frame_arc,
                source_path: self.current_path.clone(),
            };
            StitchedSession {
                tiles: vec![base_tile, new_tile],
                background: bg,
            }
        };
        self.stitched_session = if next_session.total_tile_bytes() <= stitch::MAX_STITCH_BYTES {
            Some(next_session)
        } else {
            None
        };

        if let Some(renderer) = self.renderer.as_mut() {
            renderer.clear_paste_overlay();
        }
        self.webview.borrow_mut().exec_script(
            "if(window.__glassview_paste_overlay)window.__glassview_paste_overlay({active:false});",
        );

        self.stop_anim_timer();
        self.codec_missing = None;
        self.clear_static_save_prompt();
        self.load_seq.bump();
        self.cancel_load_hint();
        self.preload.clear();
        self.order_epoch = self.order_epoch.wrapping_add(1);

        let upload = self.sync_uploaded_frame(&frame);
        self.doc
            .shift_for_canvas_offset(plan.base_offset.0 as f32, plan.base_offset.1 as f32);
        self.doc.unsaved_canvas = true;
        self.doc.dirty = true;
        self.current_asset = Some(DecodedAsset {
            width: out_w,
            height: out_h,
            frames: vec![frame],
            format_label: "PNG".to_string(),
            decode_ms: 0,
            svg_tree: None,
            svg_raster_scale: 1.0,
        });
        self.current_frame_idx = 0;
        self.anim_playing = false;
        self.current_path = None;
        self.folder_nav = FolderNav::empty();
        // Snap-in animation landed on the exact fit camera of the stitched canvas, so
        // enabling `fit_mode = true` is a 0px seamless handoff!
        self.view = ViewTransform::default();
        self.canvas_drag = CanvasDrag::None;
        if let Err(err) = upload {
            self.push_ui_state(Some(&format!("拼接完成，但画布上传失败: {err}")));
            return;
        }
        self.render_now();
        self.push_ui_state(Some(&format!(
            "已拼接到{} · {} × {}（可继续粘贴或保存）",
            edge.label_zh(),
            out_w,
            out_h
        )));
        self.refresh_cursor_at_pointer();
    }

    fn paste_stitch_from_clipboard(&mut self) {
        if self
            .stitch
            .as_ref()
            .map(|s| s.busy || s.adding)
            .unwrap_or(false)
        {
            return;
        }
        let Ok(sources) = clipboard::paste_stitch_sources_from_clipboard(self.hwnd) else {
            self.push_stitch_ui(Some("剪贴板中没有可加入的图片"));
            return;
        };
        let remaining = self
            .stitch
            .as_ref()
            .map(|s| stitch::MAX_STITCH_IMAGES.saturating_sub(s.sources.len()))
            .unwrap_or(0);
        if remaining == 0 {
            self.push_stitch_ui(Some("已达到最多 20 张图片上限"));
            return;
        }
        let total = sources.len();
        let sources: Vec<StitchAddSource> = sources
            .into_iter()
            .take(remaining)
            .map(|source| match source {
                clipboard::ClipboardStitchSource::Path(path) => StitchAddSource::Path(path),
                clipboard::ClipboardStitchSource::Frame(frame) => {
                    StitchAddSource::Frame(Arc::new(frame))
                }
            })
            .collect();
        let overflow = total.saturating_sub(sources.len());
        let seq = self.stitch_seq.wrapping_add(1);
        self.stitch_seq = seq;
        if let Some(state) = self.stitch.as_mut() {
            state.adding = true;
        }
        let tx = self.stitch_add_tx.clone();
        let hwnd_raw = self.hwnd.0 as isize;
        self.push_stitch_ui(None);
        let outcome = self.stitch_add_scheduler.submit(move || {
            let mut entries = Vec::new();
            let mut skipped = overflow;
            for source in sources {
                match source {
                    StitchAddSource::Path(path) => {
                        match stitch::probe_stitch_paths(std::slice::from_ref(&path)) {
                            Ok(mut probe) => {
                                let probe = probe.remove(0);
                                entries.push(StitchSourceEntry {
                                    path,
                                    width: probe.width,
                                    height: probe.height,
                                    is_animated: probe.animated,
                                    frame: None,
                                });
                            }
                            Err(_) => skipped += 1,
                        }
                    }
                    StitchAddSource::Frame(frame) => entries.push(StitchSourceEntry {
                        path: PathBuf::new(),
                        width: frame.width,
                        height: frame.height,
                        is_animated: false,
                        frame: Some(frame),
                    }),
                }
            }
            let _ = tx.send(StitchAddMsg {
                seq,
                entries,
                skipped,
                clipboard: true,
            });
            unsafe {
                let _ = PostMessageW(
                    HWND(hwnd_raw as *mut _),
                    WM_APP_STITCH_ADDED,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        });
        if outcome == crate::app::workers::SubmitOutcome::Closed {
            if let Some(state) = self.stitch.as_mut() {
                state.adding = false;
            }
        }
    }

    fn fit_window_to_image(&mut self, img_w: u32, img_h: u32) {
        unsafe {
            let monitor = MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if !GetMonitorInfoW(monitor, &mut mi).as_bool() {
                return;
            }
            // P1-1: size against the monitor the window is actually on, using its effective
            // DPI (one image pixel = one 96-DPI logical pixel) and its work area.
            let mut dpi_x = 96u32;
            let mut dpi_y = 96u32;
            if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_err()
                || dpi_x == 0
            {
                dpi_x = GetDpiForWindow(self.hwnd);
            }
            let work = mi.rcWork;
            let (x, y, win_w, win_h) = fit_window_rect(
                img_w,
                img_h,
                (work.left, work.top, work.right, work.bottom),
                dpi_x,
            );
            let _ = SetWindowPos(self.hwnd, None, x, y, win_w, win_h, SWP_NOZORDER);
            if let Some(renderer) = self.renderer.as_mut() {
                let _ = renderer.resize(win_w as u32, win_h as u32);
            }
            self.webview.borrow().resize(win_w, win_h);
        }
    }

    /// Open Windows' own Default Apps page without trying to forge `UserChoice`.
    /// After Settings actually takes foreground and the user returns, query the
    /// effective handlers and report them instead of claiming success.
    fn open_default_apps_settings(&mut self) {
        let uri = default_apps::default_apps_uri();
        if !open_external_uri(self.hwnd, uri) {
            self.push_ui_state(Some(default_apps::settings_launch_failed()));
            return;
        }
        self.default_apps_saw_other_focus = false;
        self.default_apps_await_until_ms =
            current_unix_ms().saturating_add(DEFAULT_APPS_AWAIT_MAX_MS);
        unsafe {
            let _ = SetTimer(
                self.hwnd,
                DEFAULT_APPS_RECHECK_TIMER_ID,
                DEFAULT_APPS_RECHECK_INTERVAL_MS,
                None,
            );
        }
        self.push_ui_state(Some(default_apps::settings_guidance()));
    }

    fn on_default_apps_focus_check(&mut self) {
        let now = current_unix_ms();
        if now >= self.default_apps_await_until_ms {
            self.default_apps_await_until_ms = 0;
            self.default_apps_saw_other_focus = false;
            unsafe {
                let _ = KillTimer(self.hwnd, DEFAULT_APPS_RECHECK_TIMER_ID);
            }
            return;
        }
        // Initially our editor is foreground while Settings is launching. Once
        // another window has had focus and GlassView is foreground again, the
        // user has come back from Settings; read the real result at that point.
        let foreground = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
        if foreground != self.hwnd {
            self.default_apps_saw_other_focus = true;
            return;
        }
        if self.default_apps_saw_other_focus {
            self.default_apps_await_until_ms = 0;
            self.default_apps_saw_other_focus = false;
            unsafe {
                let _ = KillTimer(self.hwnd, DEFAULT_APPS_RECHECK_TIMER_ID);
            }
            let summary = default_apps_summary();
            self.push_default_apps_to_ui();
            self.push_ui_state(Some(&summary));
        }
    }

    fn push_ui_state(&self, toast: Option<&str>) {
        let has_image = self.current_asset.is_some();
        let file_name = match self.current_path.as_ref() {
            Some(p) => p.file_name().and_then(|n| n.to_str()).unwrap_or(""),
            // P1-1: an image pasted from the clipboard has no file behind it yet.
            None if has_image => CLIPBOARD_IMAGE_NAME,
            None => "",
        };
        let is_clipboard = has_image && self.current_path.is_none();
        let (w, h, decode_ms, fmt_label, is_anim) = self
            .current_asset
            .as_ref()
            .map(|a| {
                (
                    a.width,
                    a.height,
                    a.decode_ms,
                    a.format_label.as_str(),
                    a.is_animated(),
                )
            })
            .unwrap_or((0, 0, 0, "", false));

        let toast_js = match toast {
            Some(t) => format!("\"{}\"", escape_js_string(t)),
            None => "null".to_string(),
        };
        let (codec_msg_js, codec_uri_js) = match &self.codec_missing {
            Some((m, u)) => (
                format!("\"{}\"", escape_js_string(m)),
                format!("\"{}\"", escape_js_string(u)),
            ),
            None => ("null".to_string(), "null".to_string()),
        };

        // P2-2: while an annotation is selected the property bar reflects THAT item's
        // properties (color / stroke / font size / badge size / shape …) instead of the
        // tool defaults, so the swatches, the font-size stepper and the callout size chips
        // highlight what the user is actually editing.
        let mut ui_color = self.style.color_rgb;
        let mut ui_stroke = self.style.stroke_width;
        let mut ui_box_shape = self.style.box_shape;
        let mut ui_mosaic_mode = self.style.mosaic_mode;
        let mut ui_stroke_variant = self.style.stroke_variant;
        let mut ui_font_size = self.style.font_size;
        let mut ui_text_bg = self.style.text_bg_rgb;
        let mut ui_callout_radius = self.style.callout_radius;
        let mut selected_kind = "";
        if let Some(sel) = self.doc.selected_id {
            if let Some(item) = self.doc.items.iter().find(|i| i.id == sel) {
                match &item.kind {
                    AnnotationKind::RectBox {
                        shape,
                        color_rgb,
                        stroke_width,
                        ..
                    } => {
                        selected_kind = "box";
                        ui_box_shape = *shape;
                        ui_color = *color_rgb;
                        ui_stroke = *stroke_width;
                    }
                    AnnotationKind::Arrow {
                        color_rgb,
                        stroke_width,
                        ..
                    } => {
                        selected_kind = "arrow";
                        ui_color = *color_rgb;
                        ui_stroke = *stroke_width;
                    }
                    AnnotationKind::Mosaic { mode, .. } => {
                        selected_kind = "mosaic";
                        ui_mosaic_mode = *mode;
                    }
                    AnnotationKind::Stroke {
                        color_rgb,
                        stroke_width,
                        highlighter,
                        ..
                    } => {
                        selected_kind = "stroke";
                        ui_color = *color_rgb;
                        ui_stroke = *stroke_width;
                        ui_stroke_variant = if *highlighter {
                            StrokeVariant::Highlighter
                        } else {
                            StrokeVariant::Freehand
                        };
                    }
                    AnnotationKind::Text {
                        color_rgb,
                        font_size,
                        bg_rgb,
                        ..
                    } => {
                        selected_kind = "text";
                        ui_color = *color_rgb;
                        ui_font_size = *font_size;
                        ui_text_bg = *bg_rgb;
                    }
                    AnnotationKind::Callout {
                        color_rgb, radius, ..
                    } => {
                        selected_kind = "callout";
                        ui_color = *color_rgb;
                        ui_callout_radius = *radius;
                    }
                }
            }
        }
        let text_bg_js: i64 = ui_text_bg.map(|c| c as i64).unwrap_or(-1);
        let maximized = unsafe { IsZoomed(self.hwnd).as_bool() };
        let folder_index = self.folder_index_1based();
        let file_size = self.current_file_size();
        let portable_mode = AppConfig::is_portable_mode();
        let edition_label = updater::build_kind_label(APP_VERSION, portable_mode);
        let script = format!(
            "if(window.__glassview_update){{window.__glassview_update({{has_image:{},file_name:\"{}\",format_label:\"{}\",width:{},height:{},decode_ms:{},zoom:{:.4},folder_count:{},folder_index:{},file_size:{},is_clipboard:{},maximized:{},is_maximized:{},light_theme:{},theme_mode:\"{}\",bg_plate:\"{}\",window_opacity:{:.3},pill_opacity:{:.3},blur_radius:{},auto_hide_chrome:{},single_instance:{},auto_check_updates:{},update_channel:\"{}\",show_notes_after_update:{},portable_mode:{},edition_label:\"{}\",app_version:\"{}\",update_url:\"{}\",pinned:{},is_animated:{},anim_playing:{},mode:\"{}\",tool:\"{}\",color_rgb:{},stroke_width:{:.1},box_shape:\"{}\",mosaic_mode:\"{}\",stroke_variant:\"{}\",text_bg_rgb:{},font_size:{:.1},callout_radius:{:.1},selected_kind:\"{}\",crop_aspect:\"{}\",dirty:{},can_undo:{},can_redo:{},has_selection:{},codec_missing_msg:{},codec_missing_uri:{},filmstrip_visible:{},folder_token:\"{}\",recycle_confirm:{},jpeg_quality:{},static_save_confirm:{},static_save_kind:\"{}\",static_save_frames:{},static_save_overwrites:{},pixel_grid:{},eyedropper:{},fullscreen:{},slideshow:{},slideshow_paused:{},slideshow_interval_ms:{},sort_mode:\"{}\",sort_ascending:{},compare_active:{},compare_mode:\"{}\",compare_b:\"{}\",toast:{}}});}}",
            has_image,
            escape_js_string(file_name),
            escape_js_string(fmt_label),
            w,
            h,
            decode_ms,
            self.view.zoom,
            self.folder_nav.files.len(),
            folder_index,
            file_size,
            is_clipboard,
            maximized,
            maximized,
            self.effective_light_theme(),
            self.config.theme_mode.as_str(),
            self.config.bg_plate.as_str(),
            self.config.window_opacity,
            self.config.pill_opacity,
            self.config.blur_radius,
            self.config.auto_hide_chrome,
            self.config.single_instance,
            self.config.auto_check_updates,
            self.config.update_channel.as_str(),
            self.config.show_notes_after_update,
            portable_mode,
            edition_label,
            APP_VERSION,
            escape_js_string(&self.config.update_manifest_url),
            self.pinned,
            is_anim,
            self.anim_playing,
            self.mode.as_str(),
            self.tool.as_str(),
            ui_color,
            ui_stroke,
            ui_box_shape.as_str(),
            ui_mosaic_mode.as_str(),
            ui_stroke_variant.as_str(),
            text_bg_js,
            ui_font_size,
            ui_callout_radius,
            selected_kind,
            self.crop_aspect.as_str(),
            self.doc.dirty,
            self.doc.can_undo(),
            self.doc.can_redo(),
            self.doc.selected_id.is_some(),
            codec_msg_js,
            codec_uri_js,
            self.config.filmstrip_visible,
            escape_js_string(&self.folder_token()),
            self.pending_recycle.is_some(),
            self.config.jpeg_quality,
            self.pending_static_save.is_some(),
            self.pending_static_save.map(|k| k.as_str()).unwrap_or(""),
            self.current_asset.as_ref().map(|a| a.frames.len()).unwrap_or(0),
            self.current_path
                .as_deref()
                .map(export::is_direct_writable_format)
                .unwrap_or(false),
            self.config.pixel_grid,
            self.eyedropper,
            self.fullscreen.is_some(),
            self.slideshow.active,
            self.slideshow.paused,
            self.config.slideshow_interval_ms,
            self.config.sort_mode.as_str(),
            self.config.sort_ascending,
            self.compare.is_some(),
            self.compare.as_ref().map(|c| c.mode.as_str()).unwrap_or(""),
            escape_js_string(self.compare.as_ref().map(|c| c.name_b.as_str()).unwrap_or("")),
            toast_js
        );
        self.webview.borrow_mut().exec_script(&script);
    }

    /// 1-based position of the currently open file inside its folder (0 when unknown).
    fn folder_index_1based(&self) -> usize {
        match self.current_path.as_deref() {
            Some(p) => folder_nav::index_of(&self.folder_nav.files, p).map_or(0, |i| i + 1),
            None => 0,
        }
    }

    /// Size in bytes of the currently open file (0 when unknown).
    fn current_file_size(&self) -> u64 {
        file_size_of(self.current_path.as_deref())
    }

    fn apply_visual_settings(&mut self) {
        let light = self.effective_light_theme();
        if let Some(renderer) = self.renderer.as_mut() {
            renderer.light_theme = light;
            renderer.bg_plate = self.config.bg_plate;
            renderer.window_opacity = self.config.window_opacity;
            // P3-1: "恢复默认" also brings the pixel grid back to its default (on).
            renderer.pixel_grid = self.config.pixel_grid;
            // "恢复默认" resets blur_radius back to 22: push it into the compositor blur too,
            // otherwise the sigma would stay at whatever the slider last set.
            let _ = renderer.set_glass_blur_px(self.config.blur_radius as f32);
        }
        // P1-2: re-pick the backdrop material for the new theme (Win11 DWM acrylic → Win10
        // legacy acrylic tint → semi-transparent solid), then redraw.
        let _ = apply_window_backdrop(self.hwnd, light);
        self.render_now();
    }

    /// M1b-4: mirrors the UI's visible glass surfaces (CSS px) into the in-canvas D2D glass
    /// compositor. The CSS rects are scaled by the window DPI factor to physical client
    /// pixels, then pushed to the renderer, which composites the blur for those rects from
    /// each frame's own backdrop — no compositor effect, no settle pass, no slot bookkeeping.
    /// An empty list (chrome hidden / every popover closed) clears every glass rect, so no
    /// blurred ghost stays on the canvas. When the scaled set differs from the last one, a
    /// frame is rendered right away so the change lands in the same turn.
    fn apply_glass_regions(&mut self) {
        let dpi_scale = self.webview.borrow().dpi_scale();
        let rects = scale_glass_rects_css(&self.glass_regions_css, dpi_scale);
        if rects == self.glass_rects_phys {
            return;
        }
        self.glass_rects_phys = rects.clone();
        if let Some(renderer) = self.renderer.as_mut() {
            let _ = renderer.set_glass_rects(&rects);
        }
        self.render_now();
    }

    /// P3-3: screen point the zoom is anchored around: viewport centre normally and in
    /// split-wipe compare, the centre of the pane under the cursor in side-by-side compare.
    fn zoom_anchor_center(&self, w: f32, h: f32, pointer_x: f32) -> (f32, f32) {
        match self.compare.as_ref() {
            Some(c) => compare::zoom_center(w, h, c.mode, pointer_x),
            None => (w * 0.5, h * 0.5),
        }
    }

    fn zoom_by(&mut self, factor: f32, anchor: Option<(f32, f32)>) {
        if self.current_asset.is_none() {
            return;
        }
        let old_zoom = self.view.zoom;
        let new_zoom = (old_zoom * factor).clamp(0.05, 16.0);
        self.view.fit_mode = false;

        if let Some((ax, ay)) = anchor {
            let mut rc = RECT::default();
            unsafe {
                let _ = GetClientRect(self.hwnd, &mut rc);
            }
            // P3-3: in side-by-side compare the zoom anchors on the pane under the cursor
            // (split-wipe and the normal view anchor on the viewport centre).
            let (cx, cy) = self.zoom_anchor_center(
                (rc.right - rc.left) as f32,
                (rc.bottom - rc.top) as f32,
                ax,
            );
            let ratio = new_zoom / old_zoom;
            self.view.pan_x = (ax - cx) - ((ax - cx) - self.view.pan_x) * ratio;
            self.view.pan_y = (ay - cy) - ((ay - cy) - self.view.pan_y) * ratio;
        }

        self.view.zoom = new_zoom;
        self.render_now();
        self.schedule_svg_reraster_check();
        self.push_ui_state(None);
    }

    fn toggle_fit_actual(&mut self) {
        if self.current_asset.is_none() {
            return;
        }
        if self.view.fit_mode {
            self.view.fit_mode = false;
            self.view.zoom = 1.0;
            self.view.pan_x = 0.0;
            self.view.pan_y = 0.0;
        } else {
            self.view.fit_mode = true;
        }
        self.render_now();
        self.schedule_svg_reraster_check();
        self.push_ui_state(None);
    }

    fn enter_mode(&mut self, next: EditorMode) {
        if self.current_asset.is_none() {
            return;
        }
        // P3-1: the colour eyedropper is a View-mode tool only — entering Annotate / Crop
        // disarms it (and takes its HUD down in the same state push).
        if next != EditorMode::View {
            self.exit_eyedropper(None);
            // P3-3: compare is a View-mode surface — entering Annotate / Crop leaves it.
            self.clear_compare_state();
            // P3-2: leaving View pauses a running slideshow (it never advances through an
            // editing mode); Space or F5 resumes / restarts it.
            self.auto_pause_slideshow();
        }
        self.mode = next;
        self.draft_item = None;
        self.canvas_drag = CanvasDrag::None;
        if next == EditorMode::Crop {
            self.stop_anim_timer();
            let (iw, ih) = self
                .current_asset
                .as_ref()
                .map(|a| (a.width as f32, a.height as f32))
                .unwrap_or((100.0, 100.0));
            self.crop_draft = Some(self.doc.crop.unwrap_or(RectF {
                x: iw * 0.1,
                y: ih * 0.1,
                w: iw * 0.8,
                h: ih * 0.8,
            }));
            self.view.fit_mode = true;
        } else {
            self.crop_draft = None;
            if next == EditorMode::View {
                self.doc.selected_id = None;
                self.schedule_anim_tick();
            } else {
                self.stop_anim_timer();
            }
        }
        self.render_now();
        self.push_ui_state(None);
    }

    fn open_ime_at(
        &mut self,
        img_pt: PointF,
        existing: Option<(u64, String, u32, f32, Option<u32>)>,
    ) {
        // P3-2: the text box owns the keyboard while it is open — a slideshow pauses.
        self.auto_pause_slideshow();
        let Some(screen) = self
            .renderer
            .as_ref()
            .map(|renderer| renderer.image_to_screen(img_pt, &self.view, &self.doc, self.mode))
        else {
            return;
        };
        let dpi = self.webview.borrow().dpi_scale();
        let css_x = screen.x / dpi;
        let css_y = screen.y / dpi;

        let (edit_id, text, rgb, font_size, bg_rgb) = existing.unwrap_or((
            0,
            String::new(),
            self.style.color_rgb,
            self.style.font_size,
            self.style.text_bg_rgb,
        ));
        self.pending_text_pos = Some(img_pt);
        self.ime_active = true;

        let color_hex = format!("#{:06X}", rgb & 0xFFFFFF);
        let bg_hex_js = match bg_rgb {
            Some(c) => format!("\"#{:06X}\"", c & 0xFFFFFF),
            None => "null".to_string(),
        };
        // P2-2: WYSIWYG overlay geometry. The canvas draws the text at image-space font
        // size `font_size`, so on screen it is `font_size × zoom / dpi` CSS px with the
        // inner padding from `text_pad`. Pass the exact same numbers to the textarea — no
        // fixed 14–42px clamp — so at high zoom the input box matches the glyphs it edits.
        let css_scale = self.view.zoom / dpi;
        let (pad_x, pad_y) = text_pad(font_size, bg_rgb.is_some());
        let css_font_px = (font_size * css_scale).max(4.0);
        let pad_x_css = pad_x * css_scale;
        let pad_y_css = pad_y * css_scale;
        let script = format!(
            "if(window.__glassview_open_text_editor){{window.__glassview_open_text_editor({{x:{:.2},y:{:.2},edit_id:{},text:\"{}\",color_hex:\"{}\",font_size:{:.2},pad_x:{:.2},pad_y:{:.2},bg_hex:{}}});}}",
            css_x,
            css_y,
            edit_id,
            escape_js_string(&text),
            color_hex,
            css_font_px,
            pad_x_css,
            pad_y_css,
            bg_hex_js
        );
        self.webview.borrow_mut().exec_script(&script);
        self.webview.borrow().focus_webview();
    }

    /// P2-3: which static-rasterization warning the current picture needs before an
    /// in-place save, if any (multi-frame GIF / animated WebP, or an SVG vector drawing).
    fn static_save_risk(&self) -> Option<StaticRasterRisk> {
        if self
            .current_path
            .as_deref()
            .map(decode::is_multipage_tiff)
            .unwrap_or(false)
        {
            return Some(StaticRasterRisk::MultiPageTiff);
        }
        let asset = self.current_asset.as_ref()?;
        decode::static_raster_risk(
            self.current_path.as_deref(),
            asset.frames.len(),
            asset.svg_tree.is_some(),
        )
    }

    /// P2-3: entry point for Ctrl+S / 保存. Animated GIF / animated WebP / SVG first raise
    /// the glass risk dialog (另存为副本（推荐）/ 仍继续 / 取消) instead of silently
    /// flattening the animation or rasterizing the vector drawing; every other picture
    /// saves straight away. 另存为 (`force_save_as`) already writes a copy and is never
    /// intercepted.
    fn perform_save(&mut self, force_save_as: bool) -> bool {
        if !force_save_as && self.pending_static_save.is_none() {
            if let Some(kind) = self.static_save_risk() {
                self.pending_static_save = Some(kind);
                self.push_ui_state(None);
                return false;
            }
        }
        self.perform_save_inner(force_save_as)
    }

    /// P2-3: answers the static-rasterization risk dialog.
    /// - "copy"     -> 另存为副本（推荐）: Save-As dialog, the original file stays untouched;
    /// - "continue" -> 仍继续: the normal save (an animated WebP is overwritten in place as
    ///   a static lossless WebP; GIF / SVG fall through to the Save-As dialog
    ///   because those containers cannot be written back);
    /// - anything else -> 取消.
    fn resolve_static_save(&mut self, choice: &str) {
        let Some(kind) = self.pending_static_save.take() else {
            return;
        };
        // Clear the dialog flag in the UI before anything else; a Save-As dialog or the
        // overwrite toast pushes fresh state right after.
        self.push_ui_state(None);
        match choice {
            "copy" => {
                self.perform_save_inner(true);
            }
            "continue" => {
                self.perform_save_inner(kind == StaticRasterRisk::MultiPageTiff);
            }
            _ => {
                self.after_save_nav = None;
            }
        }
    }

    /// P2-3: runs the save and, once it really succeeded, continues any navigation that was
    /// parked behind the unsaved-changes modal ("保存并继续"). A cancelled or failed save
    /// drops that continuation.
    fn perform_save_inner(&mut self, force_save_as: bool) -> bool {
        let ok = self.perform_save_core(force_save_as);
        if ok {
            if let Some(nav) = self.after_save_nav.take() {
                self.execute_nav(nav);
            }
        } else {
            self.after_save_nav = None;
        }
        ok
    }

    fn perform_save_core(&mut self, force_save_as: bool) -> bool {
        let Some(frame) = self.current_frame().cloned() else {
            return false;
        };
        let was_untitled = self.current_path.is_none();
        if !force_save_as
            && self.doc.is_clean_checkpoint()
            && self.pending_static_save.is_none()
            && self.current_path.is_some()
            && self.static_save_risk().is_none()
        {
            self.push_ui_state(Some("图片没有未保存的修改"));
            return true;
        }
        // P3-4 fix: the Save-As dialog is a blocking native dialog — pause a running
        // slideshow and flag the modal so no WM_TIMER pages pictures behind it.
        let hwnd = self.hwnd;
        let current = self.current_path.clone();
        let multipage_tiff = !force_save_as
            && current
                .as_deref()
                .map(decode::is_multipage_tiff)
                .unwrap_or(false);
        let ask_save_as = force_save_as
            || multipage_tiff
            || !matches!(current.as_deref(), Some(p) if export::is_direct_writable_format(p));
        if multipage_tiff {
            self.push_ui_state(Some("多页 TIFF 仅显示首页，已切换为另存为以保留原文件"));
        }
        let target_path = if ask_save_as {
            self.with_native_modal(|| save_file_dialog(hwnd, current.as_deref()))
        } else {
            current.clone()
        };

        let Some(dst) = target_path else {
            return false;
        };

        // P2-3: EXIF is read from the source file BEFORE the atomic replace — when the
        // save overwrites the original, reading afterwards would already see the new file.
        // The pixels are upright (the decoder applied the EXIF orientation), so the writer
        // always emits Orientation = 1 and the saved image is never rotated twice.
        let source_exif = self
            .current_path
            .as_deref()
            .filter(|p| p.exists())
            .map(exif::SourceExif::read)
            .filter(|e| !e.is_empty());
        let opts = export::SaveOptions {
            jpeg_quality: self.config.jpeg_quality,
            exif: source_exif,
        };

        match export::composite_document(&frame, &self.doc)
            .and_then(|out| export::save_frame_atomic_with(&dst, &out, &opts).map(|()| out))
        {
            Ok(saved_frame) => {
                let overwritten = !was_untitled && self.current_path.as_ref() == Some(&dst);
                // P3-2: the bytes on disk just changed — any cached copy of this path (and
                // an in-flight background decode of it) is stale. Overwrite re-inserts the
                // fresh saved asset right below; Save-As simply leaves the path uncached.
                self.preload.invalidate(&dst);
                eprintln!(
                    "[GlassView] preload invalidated (save): {}",
                    dst.file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default()
                );
                if overwritten {
                    let w = saved_frame.width;
                    let h = saved_frame.height;
                    let _ = self.upload_frame_recovering(&saved_frame);
                    let updated_asset = DecodedAsset {
                        width: w,
                        height: h,
                        frames: vec![saved_frame],
                        format_label: self
                            .current_asset
                            .as_ref()
                            .map(|a| a.format_label.clone())
                            .unwrap_or_else(|| "PNG".to_string()),
                        decode_ms: 0,
                        svg_tree: None,
                        svg_raster_scale: 1.0,
                    };
                    self.insert_cache(dst.clone(), updated_asset.clone());
                    self.current_asset = Some(updated_asset);
                    // P3-2: under size / modification-time order the overwritten file may
                    // have moved — re-sort so the page number and filmstrip stay truthful.
                    if self.resort_folder_keep_current() {
                        self.order_epoch = self.order_epoch.wrapping_add(1);
                        self.thumb_pending.clear();
                    }
                    // An animated WebP saved with 仍继续 is now a single static frame:
                    // stop the frame timer so the old animation cannot keep ticking.
                    self.current_frame_idx = 0;
                    self.anim_playing = false;
                    self.stop_anim_timer();
                    self.doc.reset();
                    self.view = ViewTransform::default();
                    self.mode = EditorMode::View;
                    self.render_now();
                    self.push_ui_state(Some("已覆盖原图"));
                    // P3-2: the neighbour set may have shifted after the re-sort — warm the
                    // new neighbours right away.
                    self.trigger_adjacent_preload();
                } else {
                    // An untitled image (clipboard / stitched result) has no backing file:
                    // adopt the chosen destination, reload the clean saved pixels and return
                    // to View mode. Later Ctrl+S saves in place without another dialog.
                    if was_untitled {
                        // Try the upload first, but always commit the saved path and pixels
                        // below: even when the GPU stack is mid-restart, Ctrl+S must save
                        // in place and the retry timer must be able to re-upload this frame.
                        let upload = self.sync_uploaded_frame(&saved_frame);
                        self.adopt_saved_untitled(&dst, saved_frame);
                        self.current_frame_idx = 0;
                        self.anim_playing = false;
                        self.stop_anim_timer();
                        self.doc.reset();
                        self.view = ViewTransform::default();
                        self.mode = EditorMode::View;
                        if let Err(err) = upload {
                            self.push_ui_state(Some(&format!(
                                "已保存到磁盘，但画布刷新失败: {err}"
                            )));
                            return true;
                        }
                        self.render_now();
                    } else {
                        self.doc.mark_saved();
                    }
                    // Saving a rasterized copy of a multi-page TIFF adopts the new file as
                    // the active document: the original stays untouched and the next Ctrl+S
                    // must not overwrite it.
                    let switched_from_multipage_tiff = multipage_tiff;
                    if switched_from_multipage_tiff {
                        self.current_path = Some(dst.clone());
                        if let Some(asset) = self.current_asset.as_mut() {
                            asset.format_label = format_label_for_path(&dst);
                        }
                        self.folder_nav = FolderNav::empty();
                        self.spawn_folder_scan(dst.clone());
                    }
                    self.push_ui_state(Some(&format!(
                        "已另存为 {}",
                        dst.file_name().and_then(|n| n.to_str()).unwrap_or("新文件")
                    )));
                }
                true
            }
            Err(e) => {
                self.push_ui_state(Some(&format!("保存失败: {e}")));
                false
            }
        }
    }

    fn perform_copy(&mut self) {
        let Some(frame) = self.current_frame().cloned() else {
            return;
        };
        let final_frame = if self.doc.has_edits() {
            match export::composite_document(&frame, &self.doc) {
                Ok(f) => f,
                Err(e) => {
                    self.push_ui_state(Some(&format!("合成复制失败: {e}")));
                    return;
                }
            }
        } else {
            frame
        };

        match clipboard::copy_frame_to_clipboard(self.hwnd, &final_frame) {
            Ok(()) => self.push_ui_state(Some(if self.doc.has_edits() {
                "已复制带标注的成品图到剪贴板"
            } else {
                "已复制到剪贴板"
            })),
            Err(e) => self.push_ui_state(Some(&format!("复制失败: {e}"))),
        }
    }

    fn handle_ui_action(&mut self, action: UiAction) {
        // P2-5: the WebView's popover visibility mirror is pure state — record it before
        // any modal gate or context-menu auto-dismiss so it stays accurate in every state
        // and never counts as "a real action" that would close the context menu.
        if let UiAction::PopoverState(open) = &action {
            self.popover_open = *open;
            // P3-2: a slideshow never advances behind an open popover (settings, EXIF,
            // context menu, color picker) — it pauses itself and waits for Space.
            if *open {
                self.auto_pause_slideshow();
                // P3-4 fix: the eyedropper magnifier never shares the screen with a popover.
                // Opening settings / EXIF / update card / menu disarms the picker first, so
                // the HUD cannot cover the panel and Esc closes the popover that is on top.
                self.exit_eyedropper(None);
            }
            return;
        }
        // P2-1: while the glass "移入回收站" dialog is open it is modal: only its own two
        // buttons (plus the pure layout reports) get through, so no shortcut can act on a
        // file that is waiting for confirmation.
        if self.pending_recycle.is_some() {
            match action {
                UiAction::ConfirmRecycle => self.confirm_recycle(),
                UiAction::CancelRecycle => self.cancel_recycle(),
                UiAction::HitRegions(rects) => self.webview.borrow_mut().update_hit_regions(rects),
                UiAction::GlassRegions(regions) => {
                    self.glass_regions_css = regions;
                    self.apply_glass_regions();
                }
                _ => {}
            }
            return;
        }
        // P2-3: the static-rasterization risk dialog (animated GIF/WebP, SVG) is modal the
        // same way: only its own three answers (plus the pure layout reports) get through,
        // so no shortcut can save behind the question.
        if self.pending_static_save.is_some() {
            match action {
                UiAction::StaticSaveChoice(choice) => self.resolve_static_save(&choice),
                UiAction::HitRegions(rects) => self.webview.borrow_mut().update_hit_regions(rects),
                UiAction::GlassRegions(regions) => {
                    self.glass_regions_css = regions;
                    self.apply_glass_regions();
                }
                _ => {}
            }
            return;
        }
        // P2-1: any real action taken while the canvas context menu is on screen (menu item,
        // keyboard shortcut) dismisses the menu; layout reports and background thumbnail
        // replies leave it open.
        if self.context_menu_open
            && !matches!(
                action,
                UiAction::HitRegions(_)
                    | UiAction::GlassRegions(_)
                    | UiAction::FilmstripThumbs { .. }
            )
        {
            self.context_menu_open = false;
            self.webview.borrow_mut().exec_script(
                "if(window.__glassview_close_context_menu)window.__glassview_close_context_menu();",
            );
        }
        match action {
            UiAction::UiReady => {
                self.webview.borrow_mut().flush_pending_script();
                self.push_ui_state(None);
                self.push_default_apps_to_ui();
                if self.pending_onboarding {
                    self.pending_onboarding = false;
                    self.onboarding_active = true;
                    self.webview.borrow_mut().exec_script(
                        "if(window.__glassview_onboarding)window.__glassview_onboarding(true);",
                    );
                } else if let Some(prev_ver) = self.pending_post_update_from.take() {
                    if self.config.show_notes_after_update {
                        let notes =
                            updater::notes::embedded_notes_for_range(Some(&prev_ver), APP_VERSION);
                        self.push_release_notes_modal(
                            "whats_new",
                            Some(&prev_ver),
                            APP_VERSION,
                            &notes,
                        );
                    } else {
                        self.push_ui_state(Some(&format!("已更新到琉璃看图 v{APP_VERSION}")));
                    }
                }
                if let Some(renderer) = self.renderer.as_ref() {
                    renderer.commit_composition();
                }
            }
            UiAction::HitRegions(rects) => {
                self.webview.borrow_mut().update_hit_regions(rects);
            }
            UiAction::GlassRegions(regions) => {
                self.glass_regions_css = regions;
                self.apply_glass_regions();
            }
            UiAction::DragWindow => {
                self.ui_mouse_captured = false;
                // P3-4 fix: never send WM_NCLBUTTONDOWN(HTCAPTION) to a borderless fullscreen
                // window — the system would drag it off the monitor and expose the desktop.
                if can_begin_native_window_drag(self.fullscreen.is_some()) {
                    begin_native_window_drag(self.hwnd);
                }
            }
            UiAction::SetOpacity {
                window_opacity,
                pill_opacity,
                blur_radius,
            } => {
                self.config.window_opacity = window_opacity;
                self.config.pill_opacity = pill_opacity;
                self.config.blur_radius = blur_radius;
                self.config.clamp();
                if let Some(renderer) = self.renderer.as_mut() {
                    renderer.window_opacity = self.config.window_opacity;
                    let _ = renderer.set_glass_blur_px(self.config.blur_radius as f32);
                }
                self.render_now();
                self.config.save();
            }
            UiAction::SetThemeMode(mode) => {
                self.config.theme_mode = mode;
                self.config.save();
                self.apply_visual_settings();
                self.push_ui_state(None);
            }
            UiAction::SetBgPlate(plate) => {
                self.config.bg_plate = plate;
                self.config.save();
                if let Some(renderer) = self.renderer.as_mut() {
                    renderer.bg_plate = plate;
                }
                self.render_now();
                self.push_ui_state(Some(match plate {
                    BgPlate::Checker => "透明底纹已切换为棋盘格",
                    BgPlate::Dark => "透明底纹已切换为深色底板",
                    BgPlate::Light => "透明底纹已切换为浅色底板",
                }));
            }
            UiAction::SetAutoHide(val) => {
                self.config.auto_hide_chrome = val;
                self.config.save();
                self.push_ui_state(Some(if val {
                    "已开启纯享自动隐身"
                } else {
                    "已锁定悬浮控件常显"
                }));
            }
            UiAction::SetSingleInstance(val) => {
                self.config.single_instance = val;
                self.config.save();
                self.push_ui_state(Some(if val {
                    "已切换为单窗口复用模式"
                } else {
                    "已切换为多窗口独立打开"
                }));
            }
            UiAction::ResetSettings => {
                let keep_onboarding = self.config.onboarding_completed;
                let keep_seen = self.config.last_seen_version.clone();
                self.config = AppConfig::default();
                self.config.onboarding_completed = keep_onboarding;
                self.config.last_seen_version = keep_seen;
                self.config.save();
                self.apply_visual_settings();
                self.push_ui_state(Some("已恢复默认琉璃外观设置"));
            }
            UiAction::TogglePin => {
                self.pinned = !self.pinned;
                unsafe {
                    let insert = if self.pinned {
                        HWND_TOPMOST
                    } else {
                        HWND_NOTOPMOST
                    };
                    let _ = SetWindowPos(self.hwnd, insert, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
                }
                self.push_ui_state(Some(if self.pinned {
                    "已置顶窗口"
                } else {
                    "已取消置顶"
                }));
            }
            UiAction::Minimize => unsafe {
                let _ = ShowWindow(self.hwnd, SW_MINIMIZE);
            },
            UiAction::ToggleMaximize => {
                if self.fullscreen.is_some() {
                    // P3-2: a title-bar double-click in fullscreen leaves fullscreen
                    // instead of trying to maximize a borderless full-monitor window.
                    self.exit_fullscreen(true);
                } else {
                    unsafe {
                        let zoomed = IsZoomed(self.hwnd).as_bool();
                        let _ =
                            ShowWindow(self.hwnd, if zoomed { SW_RESTORE } else { SW_MAXIMIZE });
                    }
                }
            }
            UiAction::Close => {
                self.guard_dirty_or_run(PendingNav::Close);
            }
            UiAction::Prev => {
                self.guard_dirty_or_run(PendingNav::StepFolder(-1));
            }
            UiAction::Next => {
                self.guard_dirty_or_run(PendingNav::StepFolder(1));
            }
            UiAction::ZoomIn => self.zoom_by(1.25, None),
            UiAction::ZoomOut => self.zoom_by(0.8, None),
            UiAction::ZoomFit => self.toggle_fit_actual(),
            UiAction::RotateCw => {
                if self.current_asset.is_some() {
                    // P3-3: rotation is a single-picture view transform — leave compare first.
                    if self.compare.is_some() {
                        self.exit_compare(false);
                    }
                    // Unified rule for rotation & flip: View mode = non-destructive viewing
                    // adjustment (no undo entry, never dirties); Annotate/Crop = undoable edit.
                    if self.mode == EditorMode::View {
                        self.doc.rotate_view_cw();
                    } else {
                        self.doc.rotate_edit_cw();
                    }
                    self.stitched_session = None;
                    self.view.fit_mode = true;
                    self.render_now();
                    self.push_ui_state(None);
                }
            }
            UiAction::FlipH => {
                if self.current_asset.is_some() {
                    if self.compare.is_some() {
                        self.exit_compare(false);
                    }
                    if self.mode == EditorMode::View {
                        self.doc.flip_view_h();
                    } else {
                        self.doc.flip_edit_h();
                    }
                    self.stitched_session = None;
                    self.render_now();
                    self.push_ui_state(None);
                }
            }
            UiAction::OpenFile => {
                // P3-4 fix: native Open dialog = blocking modal — pause + flag the slideshow.
                let hwnd = self.hwnd;
                if let Some(paths) = self.with_native_modal(|| open_file_dialog_multi(hwnd)) {
                    self.handle_dropped_paths(paths);
                }
            }
            UiAction::OpenStitch => {
                if self.stitch.is_some() {
                    let hwnd = self.hwnd;
                    if let Some(paths) = self.with_native_modal(|| open_file_dialog_multi(hwnd)) {
                        self.append_stitch_paths(paths);
                    }
                    return;
                }
                let hwnd = self.hwnd;
                if let Some(paths) = self.with_native_modal(|| open_file_dialog_multi(hwnd)) {
                    let files: Vec<PathBuf> = paths.into_iter().filter(|p| p.is_file()).collect();
                    if files.is_empty() {
                        return;
                    }
                    if self.current_asset.is_some() {
                        if files.len() == 1 {
                            let path = files.into_iter().next().unwrap();
                            self.start_paste_overlay_from_path(path);
                        } else {
                            self.open_stitch_including_current(files);
                        }
                    } else {
                        self.open_stitch_with_paths(files, None);
                    }
                }
            }
            UiAction::StitchRemove(index) => self.stitch_remove(index),
            UiAction::StitchMove { index, delta } => self.stitch_move(index, delta),
            UiAction::StitchSetDirection(direction) => {
                let background = self
                    .stitch
                    .as_ref()
                    .map(|s| s.options.background)
                    .unwrap_or_default();
                self.stitch_set_options(direction, background);
            }
            UiAction::StitchSetBackground(background) => {
                let direction = self
                    .stitch
                    .as_ref()
                    .map(|s| s.options.direction)
                    .unwrap_or_default();
                self.stitch_set_options(direction, background);
            }
            UiAction::StitchConfirm => self.stitch_confirm(),
            UiAction::StitchCancel => self.close_stitch(),
            UiAction::StitchPaste => self.paste_stitch_from_clipboard(),
            UiAction::CopyImage => self.perform_copy(),
            UiAction::PasteImage => self.paste_from_clipboard(),
            UiAction::PasteOverlayReplace => self.replace_with_paste_overlay(),
            UiAction::PasteOverlayCancel => self.cancel_paste_overlay(true),
            UiAction::RestitchTile => {
                if let Some(tile_idx) = self.context_menu_tile.take() {
                    self.detach_stitched_tile(tile_idx, None);
                }
            }
            UiAction::ToggleAnim => {
                if self
                    .current_asset
                    .as_ref()
                    .map(|a| a.is_animated())
                    .unwrap_or(false)
                {
                    self.anim_playing = !self.anim_playing;
                    self.schedule_anim_tick();
                    self.push_ui_state(None);
                }
            }
            UiAction::OpenUri(uri) => {
                open_external_uri(self.hwnd, &uri);
            }
            // Phase 3 Editor Actions
            UiAction::SetMode(m) => {
                if self.paste_overlay.is_some() && m == EditorMode::Crop {
                    self.cancel_paste_overlay(true);
                }
                self.enter_mode(m);
                self.refresh_cursor_at_pointer();
            }
            UiAction::SetTool(t) => {
                self.tool = t;
                if t != ToolKind::Select {
                    self.doc.selected_id = None;
                }
                self.render_now();
                self.push_ui_state(None);
                self.refresh_cursor_at_pointer();
            }
            UiAction::SetColor(rgb) => {
                // P2-2: any 24-bit RGB from the preset swatches or the custom color picker
                // applies to the selected annotation live and becomes the color for new ones.
                let rgb = rgb & 0x00FF_FFFF;
                self.style.color_rgb = rgb;
                self.doc.apply_color_to_selected(rgb);
                self.render_now();
                self.push_ui_state(None);
            }
            UiAction::SetStrokeWidth(w) => {
                self.style.stroke_width = w.clamp(1.0, 24.0);
                self.style.mosaic_size = (w * 3.5).clamp(8.0, 32.0);
                // P2-2: stroke width no longer touches the text font size — the two are
                // independent properties and each applies only to the kinds that use it.
                self.doc.apply_stroke_width_to_selected(
                    self.style.stroke_width,
                    self.style.mosaic_size,
                );
                self.render_now();
                self.push_ui_state(None);
            }
            UiAction::SetBoxShape(shape) => {
                self.style.box_shape = shape;
                self.doc.apply_box_shape_to_selected(shape);
                self.render_now();
                self.push_ui_state(None);
            }
            UiAction::SetMosaicMode(mode) => {
                self.style.mosaic_mode = mode;
                self.doc.apply_mosaic_mode_to_selected(mode);
                self.render_now();
                self.push_ui_state(None);
            }
            UiAction::SetStrokeVariant(v) => {
                self.style.stroke_variant = v;
                self.doc.apply_stroke_variant_to_selected(v);
                self.render_now();
                self.push_ui_state(None);
            }
            UiAction::SetTextBg(bg) => {
                self.style.text_bg_rgb = bg.map(|c| c & 0x00FF_FFFF);
                self.doc.apply_text_bg_to_selected(self.style.text_bg_rgb);
                self.render_now();
                self.push_ui_state(None);
            }
            UiAction::SetFontSize(size) => {
                // P2-2: the `− 24px +` stepper — independent of stroke_width, applies to the
                // selected text annotation when there is one and to new text otherwise.
                // `snap_font_size` clamps to 20..=72 and lands on the 4px stepper grid.
                self.style.font_size = snap_font_size(size);
                self.doc.apply_font_size_to_selected(self.style.font_size);
                self.render_now();
                self.push_ui_state(None);
            }
            UiAction::SetCalloutSize(radius) => {
                // P2-2: callout size presets (小 / 中 / 大). The tool's default radius stays
                // inside the preset range; a selected badge follows the chip too.
                let lo = CALLOUT_SIZE_PRESETS[0];
                let hi = CALLOUT_SIZE_PRESETS[CALLOUT_SIZE_PRESETS.len() - 1];
                self.style.callout_radius = radius.clamp(lo, hi);
                self.doc
                    .apply_callout_radius_to_selected(self.style.callout_radius);
                self.render_now();
                self.push_ui_state(None);
            }
            UiAction::Undo => {
                if self.doc.undo() {
                    self.render_now();
                    self.push_ui_state(None);
                }
            }
            UiAction::Redo => {
                if self.doc.redo() {
                    self.render_now();
                    self.push_ui_state(None);
                }
            }
            UiAction::DeleteSelected => {
                if self.doc.delete_selected() {
                    self.render_now();
                    self.push_ui_state(None);
                }
            }
            UiAction::SetCropAspect(aspect) => {
                self.crop_aspect = aspect;
                if let (Some(ratio), Some(asset), Some(cur)) =
                    (aspect.ratio(), &self.current_asset, self.crop_draft)
                {
                    let iw = asset.width as f32;
                    let ih = asset.height as f32;
                    let cx = cur.x + cur.w * 0.5;
                    let cy = cur.y + cur.h * 0.5;
                    let mut nw = cur.w;
                    let mut nh = nw / ratio;
                    if nh > ih {
                        nh = ih * 0.9;
                        nw = nh * ratio;
                    }
                    if nw > iw {
                        nw = iw * 0.9;
                        nh = nw / ratio;
                    }
                    self.crop_draft = Some(
                        RectF {
                            x: (cx - nw * 0.5).clamp(0.0, (iw - nw).max(0.0)),
                            y: (cy - nh * 0.5).clamp(0.0, (ih - nh).max(0.0)),
                            w: nw,
                            h: nh,
                        }
                        .clamp_to_image(iw, ih),
                    );
                    self.render_now();
                }
                self.push_ui_state(None);
            }
            UiAction::ApplyCrop => {
                if let (Some(c), Some(asset)) = (self.crop_draft.take(), &self.current_asset) {
                    let clamped = c.clamp_to_image(asset.width as f32, asset.height as f32);
                    if clamped.w >= 8.0 && clamped.h >= 8.0 {
                        self.doc.push_undo_snapshot();
                        self.doc.crop = Some(clamped);
                        self.doc.dirty = self.doc.has_unsaved_edits();
                        self.stitched_session = None;
                    }
                }
                self.mode = EditorMode::Annotate;
                self.view.fit_mode = true;
                self.render_now();
                self.push_ui_state(Some("已应用非破坏性裁剪（Ctrl+Z 可撤回）"));
            }
            UiAction::CancelCrop => {
                self.crop_draft = None;
                self.mode = EditorMode::View;
                self.view.fit_mode = true;
                self.render_now();
                self.push_ui_state(None);
            }
            UiAction::ResetCrop => {
                if let Some(asset) = &self.current_asset {
                    self.doc.push_undo_snapshot();
                    self.doc.crop = None;
                    self.doc.dirty = self.doc.has_unsaved_edits();
                    self.crop_draft = Some(RectF {
                        x: 0.0,
                        y: 0.0,
                        w: asset.width as f32,
                        h: asset.height as f32,
                    });
                    self.render_now();
                    self.push_ui_state(Some("已重置裁剪框"));
                }
            }
            UiAction::CommitText { edit_id, text } => {
                self.ime_active = false;
                unsafe {
                    let _ = SetFocus(self.hwnd);
                }
                if edit_id > 0 {
                    if text.is_empty() {
                        self.doc.selected_id = Some(edit_id);
                        self.doc.delete_selected();
                    } else if self.doc.set_text_content(edit_id, text) {
                        self.doc.dirty = self.doc.has_unsaved_edits();
                    }
                } else if !text.is_empty() {
                    if let Some(pos) = self.pending_text_pos.take() {
                        self.doc.add_item(AnnotationKind::Text {
                            pos,
                            content: text,
                            color_rgb: self.style.color_rgb,
                            font_size: self.style.font_size,
                            bg_rgb: self.style.text_bg_rgb,
                        });
                    }
                }
                self.pending_text_pos = None;
                self.render_now();
                self.push_ui_state(None);
            }
            UiAction::CancelText => {
                self.ime_active = false;
                self.pending_text_pos = None;
                unsafe {
                    let _ = SetFocus(self.hwnd);
                }
            }
            UiAction::Save => {
                self.perform_save(false);
            }
            UiAction::SaveAs => {
                self.perform_save(true);
            }
            UiAction::UnsavedChoice(choice) => {
                let pending = self.pending_nav.take();
                match choice.as_str() {
                    "save" => {
                        // P2-3: park the navigation on the state so it survives the
                        // static-rasterization dialog; perform_save_inner resumes it once
                        // a save actually succeeds (and drops it on cancel/failure).
                        self.after_save_nav = pending;
                        let _ = self.perform_save(false);
                    }
                    "discard" => {
                        self.doc.dirty = false;
                        if let Some(nav) = pending {
                            self.execute_nav(nav);
                        }
                    }
                    _ => {}
                }
            }
            UiAction::CheckUpdate => self.trigger_check_update(false),
            UiAction::InstallUpdate => self.trigger_install_update(),
            UiAction::SetAutoCheckUpdates(val) => {
                self.config.auto_check_updates = val;
                self.config.save();
                if val {
                    self.arm_update_timer(UPDATE_STARTUP_DELAY_MS);
                } else {
                    unsafe {
                        let _ = KillTimer(self.hwnd, UPDATE_DELAY_TIMER_ID);
                    }
                }
                self.push_ui_state(Some(if val {
                    "已开启自动检查并后台下载更新"
                } else {
                    "已关闭自动检查更新"
                }));
            }
            UiAction::SetUpdateChannel(ch) => {
                if self.config.update_channel != ch {
                    self.config.update_channel = ch;
                    self.config.dismissed_update_version.clear();
                    self.config.save();
                    self.update_cancel.store(true, AtomicOrdering::Relaxed);
                    self.update_cancel = Arc::new(AtomicBool::new(false));
                    if self.update_job == Some(UpdateJob::BackgroundDownload) {
                        self.update_job = None;
                    }
                    self.available_update = None;
                    update_flow::cleanup_update_cache(None);
                    self.update_status_line = format!(
                        "已切换至{}通道 · GitHub Releases",
                        if ch == UpdateChannel::Beta {
                            "测试版"
                        } else {
                            "稳定版"
                        }
                    );
                    self.push_update_ui(false, false, 0, "", None, false);
                    self.push_ui_state(Some(if ch == UpdateChannel::Beta {
                        "已切换到测试版更新通道"
                    } else {
                        "已切换到稳定版更新通道"
                    }));
                    // Only check immediately when outside onboarding and auto-check is enabled.
                    if !self.onboarding_active && self.config.auto_check_updates {
                        self.trigger_check_update(true);
                    }
                }
            }
            UiAction::SetShowNotesAfterUpdate(val) => {
                self.config.show_notes_after_update = val;
                self.config.save();
                self.push_ui_state(Some(if val {
                    "更新完成后首次打开将展示更新内容"
                } else {
                    "已关闭更新后自动弹出更新内容"
                }));
            }
            UiAction::DismissUpdateVersion(ver) => {
                self.config.dismissed_update_version =
                    ver.trim().trim_start_matches(['v', 'V']).to_string();
                self.config.save();
                self.push_update_ui(
                    false,
                    false,
                    0,
                    "",
                    Some("已忽略此版本提示，可在设置中随时更新"),
                    false,
                );
            }
            UiAction::OpenCurrentReleaseNotes => {
                let notes = updater::notes::embedded_notes_for_version(APP_VERSION);
                self.push_release_notes_modal("current", None, APP_VERSION, &notes);
            }
            UiAction::SetUpdateUrl(url) => {
                let trimmed = url.trim();
                let retired = updater::is_retired_manifest_url(trimmed);
                if !trimmed.is_empty() && !retired && !updater::manifest::is_https_url(trimmed) {
                    self.push_ui_state(Some("更新源地址需为有效的 https:// 地址"));
                    return;
                }
                let next = updater::normalize_manifest_url(trimmed);
                self.config.update_manifest_url = next;
                self.config.save();
                self.push_ui_state(Some(if retired {
                    "已自动修正为官方更新源"
                } else if self.config.update_manifest_url == updater::DEFAULT_MANIFEST_URL {
                    "已使用官方更新源"
                } else {
                    "已保存自定义更新源地址"
                }));
            }
            UiAction::ResetUpdateUrl => {
                self.config.update_manifest_url = updater::DEFAULT_MANIFEST_URL.to_string();
                self.config.save();
                self.push_ui_state(Some("已恢复官方更新源"));
            }
            UiAction::OpenDefaultApps => self.open_default_apps_settings(),
            UiAction::RefreshDefaultApps => self.push_default_apps_to_ui(),
            UiAction::CompleteOnboarding => {
                self.onboarding_active = false;
                self.config.onboarding_completed = true;
                if self.config.last_seen_version.is_empty() {
                    self.config.last_seen_version = APP_VERSION.to_string();
                }
                self.config.save();
                self.arm_update_timer(UPDATE_STARTUP_DELAY_MS);
                self.push_ui_state(None);
            }
            UiAction::ReopenOnboarding => {
                self.onboarding_active = true;
                self.push_default_apps_to_ui();
                self.webview.borrow_mut().exec_script(
                    "if(window.__glassview_onboarding)window.__glassview_onboarding(true);",
                );
            }
            UiAction::OpenDataDir => {
                let dir = updater::app_data_dir();
                let _ = std::fs::create_dir_all(&dir);
                let _ = open_external_uri(self.hwnd, &dir.to_string_lossy());
            }
            // P2-1: filmstrip, info overlay, Recycle Bin & canvas context menu
            UiAction::ToggleFilmstrip => {
                self.config.filmstrip_visible = !self.config.filmstrip_visible;
                self.config.save();
                self.push_ui_state(Some(if self.config.filmstrip_visible {
                    "已显示缩略图胶片条"
                } else {
                    "已隐藏缩略图胶片条"
                }));
            }
            UiAction::OpenFolderIndex(index) => {
                let Some(path) = self.folder_nav.files.get(index).cloned() else {
                    return;
                };
                if self.current_path.as_ref() == Some(&path) {
                    return;
                }
                // Same flow as Prev/Next: unsaved annotations ask before switching. The
                // cursor/direction move only inside execute_nav after the prompt is accepted,
                // so cancelling never changes the current picture's navigation index.
                self.guard_dirty_or_run(PendingNav::OpenPath {
                    path,
                    scan_folder: false,
                    folder_index: Some(index),
                });
            }
            UiAction::FilmstripThumbs { start, count } => self.spawn_thumb_batch(start, count),
            UiAction::RequestInfo => self.push_info_to_ui(),
            UiAction::RecycleCurrent => self.request_recycle_current(),
            UiAction::ConfirmRecycle => self.confirm_recycle(),
            UiAction::CancelRecycle => self.cancel_recycle(),
            // P2-3: JPEG export quality slider + static-rasterization risk dialog answers.
            UiAction::SetJpegQuality(quality) => {
                self.config.jpeg_quality = quality.clamp(JPEG_QUALITY_MIN, JPEG_QUALITY_MAX);
                self.config.save();
                self.push_ui_state(None);
            }
            UiAction::StaticSaveChoice(choice) => self.resolve_static_save(&choice),
            // Handled at the top of this function (pure state mirror).
            UiAction::PopoverState(_) => {}
            // P3-1: high-zoom pixel grid toggle (G / context menu / settings switch) and the
            // View-mode canvas colour eyedropper (K / context menu).
            UiAction::SetPixelGrid(on) => self.set_pixel_grid(on, true),
            UiAction::ToggleEyedropper => self.toggle_eyedropper(),
            // P3-2: folder sort (key + direction), slideshow interval, F11 fullscreen, F5
            // slideshow, Space pause/resume and the layered Esc stop.
            UiAction::SetSortMode(mode) => self.set_sort(mode, self.config.sort_ascending),
            UiAction::SetSortAscending(asc) => self.set_sort(self.config.sort_mode, asc),
            UiAction::SetSlideshowInterval(ms) => self.set_slideshow_interval(ms),
            UiAction::ToggleFullscreen => self.toggle_fullscreen(),
            UiAction::ToggleSlideshow => self.toggle_slideshow(),
            UiAction::ToggleSlideshowPause => self.toggle_slideshow_pause(),
            UiAction::StopSlideshow => self.stop_slideshow(true),
            // P3-3: dual-image compare + native print.
            UiAction::CompareNext(mode) => self.compare_with_next(mode),
            UiAction::ComparePick(mode) => self.compare_pick(mode),
            UiAction::SetCompareMode(mode) => self.set_compare_mode(mode),
            UiAction::SwapCompare => self.swap_compare(),
            UiAction::ExitCompare => self.exit_compare(true),
            UiAction::ToggleCompare => self.toggle_compare(),
            UiAction::Print => self.print_current(),
            UiAction::RevealInExplorer => {
                let Some(path) = self.current_path.clone() else {
                    return;
                };
                if let Err(err) = recycle::reveal_in_explorer(&path) {
                    self.push_ui_state(Some(&format!("无法在资源管理器中显示: {err}")));
                }
            }
        }
    }

    fn handle_canvas_mousedown(&mut self, x: i32, y: i32) {
        let dpi = self.webview.borrow().dpi_scale();
        // Top 56px titlebar strip (excluding top-right buttons) or Welcome screen always drags the window natively!
        // P3-4 fix: except in borderless fullscreen, where a caption drag would slide the
        // fullscreen window off its monitor and expose the desktop.
        if (y as f32 / dpi) <= 56.0 || self.current_asset.is_none() {
            if can_begin_native_window_drag(self.fullscreen.is_some()) {
                begin_native_window_drag(self.hwnd);
            }
            return;
        }
        let Some(asset) = &self.current_asset else {
            return;
        };
        let iw = asset.width as f32;
        let ih = asset.height as f32;
        let Some(pt) = self.renderer.as_ref().map(|renderer| {
            renderer.screen_to_image(x as f32, y as f32, &self.view, &self.doc, self.mode)
        }) else {
            return;
        };
        let tol = (12.0 / self.view.zoom.max(0.1)).clamp(4.0, 48.0);

        // Interactive floating pasted image intercepts canvas clicks first so it can be
        // dragged straight to any of the 4 edges of the original image to stitch.
        if let Some(ov) = self.paste_overlay.as_ref() {
            if ov.commit.is_some() {
                return;
            }
            let (_, ov_rect) = self.paste_overlay_bounds(ov);
            if ov_rect.contains(pt, tol * 0.5) {
                let grab_offset = PointF {
                    x: pt.x - ov.x,
                    y: pt.y - ov.y,
                };
                self.last_mouse = POINT { x, y };
                self.canvas_drag = CanvasDrag::PasteDrag { grab_offset };
                unsafe {
                    SetCapture(self.hwnd);
                }
                self.sync_paste_overlay_renderer();
                self.render_now();
                self.apply_canvas_cursor(x, y);
                return;
            }
            // Clicking outside the floating pasted image pans the canvas so the user can
            // inspect or reach any edge comfortably.
            self.canvas_drag = CanvasDrag::Pan;
            self.last_mouse = POINT { x, y };
            unsafe {
                SetCapture(self.hwnd);
            }
            self.apply_canvas_cursor(x, y);
            return;
        }

        match self.mode {
            EditorMode::View => {
                // P3-3: the split-wipe divider handle grabs the drag first — pressing within
                // the handle radius drags the divider instead of panning / moving the window.
                if let Some(c) = self.compare.as_ref() {
                    if c.mode == CompareMode::Split {
                        let (vw, _) = self.canvas_size();
                        if compare::split_hit(
                            x as f32,
                            vw,
                            c.split,
                            compare::SPLIT_HANDLE_HIT_RADIUS,
                        ) {
                            self.canvas_drag = CanvasDrag::CompareSplit;
                            unsafe {
                                SetCapture(self.hwnd);
                            }
                            self.apply_canvas_cursor(x, y);
                            return;
                        }
                    }
                }
                // On a stitched canvas, arm a short long-press hold on the clicked tile so
                // holding ~380ms lifts that tile directly into re-stitch drag mode; moving
                // earlier smoothly falls back to normal pan or window drag.
                if let Some(tile_index) = self.hit_test_stitched_tile(x, y) {
                    self.canvas_drag = CanvasDrag::StitchHold {
                        tile_index,
                        start_screen: (x, y),
                        started_at: Instant::now(),
                    };
                    self.last_mouse = POINT { x, y };
                    unsafe {
                        SetCapture(self.hwnd);
                        let _ =
                            SetTimer(self.hwnd, PASTE_ANIM_TIMER_ID, PASTE_ANIM_INTERVAL_MS, None);
                    }
                    self.apply_canvas_cursor(x, y);
                    return;
                }
                if !self.view.fit_mode || !can_begin_native_window_drag(self.fullscreen.is_some()) {
                    // P3-4 fix: in borderless fullscreen a canvas drag never becomes a
                    // native caption drag — it pans the picture instead (the window stays
                    // exactly on its monitor).
                    self.canvas_drag = CanvasDrag::Pan;
                    self.last_mouse = POINT { x, y };
                    unsafe {
                        SetCapture(self.hwnd);
                    }
                    self.apply_canvas_cursor(x, y);
                } else {
                    begin_native_window_drag(self.hwnd);
                }
            }
            EditorMode::Crop => {
                let c = self.crop_draft.unwrap_or(RectF {
                    x: 0.0,
                    y: 0.0,
                    w: iw,
                    h: ih,
                });
                if let Some(handle) = hit_test_crop_handle(c, pt, tol) {
                    self.canvas_drag = CanvasDrag::CropResize { handle };
                } else if c.contains(pt, 0.0) {
                    self.canvas_drag = CanvasDrag::CropMove { last: pt };
                } else {
                    self.crop_draft = Some(RectF {
                        x: pt.x.clamp(0.0, iw),
                        y: pt.y.clamp(0.0, ih),
                        w: 1.0,
                        h: 1.0,
                    });
                    self.canvas_drag = CanvasDrag::CropNew { start: pt };
                }
                unsafe {
                    SetCapture(self.hwnd);
                }
                self.apply_canvas_cursor(x, y);
            }
            EditorMode::Annotate => {
                // 1. Always check active selection handles first so resizing works seamlessly
                if let Some((id, handle)) = self.doc.hit_test_handle(pt, tol * 1.2) {
                    self.doc.push_undo_snapshot();
                    self.canvas_drag = CanvasDrag::DragHandle { id, handle };
                    unsafe {
                        SetCapture(self.hwnd);
                    }
                    self.apply_canvas_cursor(x, y);
                    return;
                }

                // 2. Select mode (or clicking an existing item in Select mode)
                if self.tool == ToolKind::Select {
                    if let Some(hit_id) = self.doc.hit_test_item(pt, tol) {
                        self.doc.selected_id = Some(hit_id);
                        self.doc.push_undo_snapshot();
                        self.canvas_drag = CanvasDrag::MoveItem {
                            id: hit_id,
                            last: pt,
                        };
                        unsafe {
                            SetCapture(self.hwnd);
                        }
                    } else {
                        self.doc.selected_id = None;
                        if let Some(tile_index) = self.hit_test_stitched_tile(x, y) {
                            self.canvas_drag = CanvasDrag::StitchHold {
                                tile_index,
                                start_screen: (x, y),
                                started_at: Instant::now(),
                            };
                            self.last_mouse = POINT { x, y };
                            unsafe {
                                SetCapture(self.hwnd);
                                let _ = SetTimer(
                                    self.hwnd,
                                    PASTE_ANIM_TIMER_ID,
                                    PASTE_ANIM_INTERVAL_MS,
                                    None,
                                );
                            }
                        }
                    }
                    self.render_now();
                    self.push_ui_state(None);
                    self.apply_canvas_cursor(x, y);
                    return;
                }

                // 3. Text tool opens native Chinese IME overlay right at click position
                if self.tool == ToolKind::Text {
                    self.open_ime_at(pt, None);
                    return;
                }

                // 3b. P2-2: the callout tool drops an auto-numbered badge right at the
                //     click. The number is the document's current max + 1, so undo,
                //     delete and a fresh document roll the sequence back naturally.
                if self.tool == ToolKind::Callout {
                    self.doc.selected_id = None;
                    self.doc
                        .add_callout(pt, self.style.callout_radius, self.style.color_rgb);
                    self.render_now();
                    self.push_ui_state(None);
                    return;
                }

                // 4. Begin drawing a brand-new vector annotation (Box / Arrow / Mosaic / Stroke)
                self.doc.selected_id = None;
                let draft_kind = match self.tool {
                    ToolKind::RectBox => AnnotationKind::RectBox {
                        rect: RectF {
                            x: pt.x,
                            y: pt.y,
                            w: 1.0,
                            h: 1.0,
                        },
                        shape: self.style.box_shape,
                        color_rgb: self.style.color_rgb,
                        stroke_width: self.style.stroke_width,
                    },
                    ToolKind::Arrow => AnnotationKind::Arrow {
                        start: pt,
                        end: pt,
                        color_rgb: self.style.color_rgb,
                        stroke_width: self.style.stroke_width,
                    },
                    ToolKind::Mosaic => AnnotationKind::Mosaic {
                        rect: RectF {
                            x: pt.x,
                            y: pt.y,
                            w: 1.0,
                            h: 1.0,
                        },
                        mode: self.style.mosaic_mode,
                        block_size: self.style.mosaic_size,
                    },
                    ToolKind::Stroke => AnnotationKind::Stroke {
                        points: vec![pt, pt],
                        color_rgb: self.style.color_rgb,
                        stroke_width: self.style.stroke_width,
                        highlighter: self.style.stroke_variant == StrokeVariant::Highlighter,
                    },
                    _ => return,
                };
                self.draft_item = Some(AnnotationItem {
                    id: 0,
                    kind: draft_kind,
                });
                self.canvas_drag = CanvasDrag::DrawNew { start: pt };
                unsafe {
                    SetCapture(self.hwnd);
                }
                self.render_now();
                self.apply_canvas_cursor(x, y);
            }
        }
    }

    fn handle_canvas_mousemove(&mut self, x: i32, y: i32) {
        let drag = self.canvas_drag.clone();
        if matches!(drag, CanvasDrag::None) {
            return;
        }
        let Some(pt) = self.renderer.as_ref().map(|renderer| {
            renderer.screen_to_image(x as f32, y as f32, &self.view, &self.doc, self.mode)
        }) else {
            self.canvas_drag = CanvasDrag::None;
            return;
        };
        let shift = unsafe { (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0 };

        match drag {
            CanvasDrag::Pan => {
                let dx = (x - self.last_mouse.x) as f32;
                let dy = (y - self.last_mouse.y) as f32;
                self.last_mouse = POINT { x, y };
                self.view.fit_mode = false;
                self.view.pan_x += dx;
                self.view.pan_y += dy;
                if let Some(ov) = self.paste_overlay.as_mut() {
                    if ov.commit.is_none() {
                        ov.target_camera = (self.view.zoom, self.view.pan_x, self.view.pan_y);
                    }
                }
                self.render_now();
            }
            CanvasDrag::PasteDrag { grab_offset } => {
                self.last_mouse = POINT { x, y };
                if let Some(ov) = self.paste_overlay.as_mut() {
                    if ov.commit.is_none() {
                        ov.x = pt.x - grab_offset.x;
                        ov.y = pt.y - grab_offset.y;
                    }
                }
                self.update_paste_overlay_hover();
                self.sync_paste_overlay_renderer();
                self.render_now();
            }
            CanvasDrag::StitchHold { start_screen, .. } => {
                let dist = (((x - start_screen.0) as f32).powi(2)
                    + ((y - start_screen.1) as f32).powi(2))
                .sqrt();
                if dist > LONG_PRESS_MOVE_SLOP_PX {
                    self.clear_long_press_ring();
                    unsafe {
                        let _ = KillTimer(self.hwnd, PASTE_ANIM_TIMER_ID);
                    }
                    if self.mode == EditorMode::View {
                        if !self.view.fit_mode
                            || !can_begin_native_window_drag(self.fullscreen.is_some())
                        {
                            self.canvas_drag = CanvasDrag::Pan;
                            let dx = (x - self.last_mouse.x) as f32;
                            let dy = (y - self.last_mouse.y) as f32;
                            self.last_mouse = POINT { x, y };
                            self.view.fit_mode = false;
                            self.view.pan_x += dx;
                            self.view.pan_y += dy;
                            self.render_now();
                        } else {
                            self.canvas_drag = CanvasDrag::None;
                            self.render_now();
                            begin_native_window_drag(self.hwnd);
                            return;
                        }
                    } else {
                        self.canvas_drag = CanvasDrag::None;
                        unsafe {
                            let _ = ReleaseCapture();
                        }
                        self.render_now();
                    }
                }
            }
            CanvasDrag::DrawNew { start } => {
                if let Some(draft) = &mut self.draft_item {
                    match &mut draft.kind {
                        AnnotationKind::RectBox { rect, .. }
                        | AnnotationKind::Mosaic { rect, .. } => {
                            *rect = RectF::from_points(start, pt);
                        }
                        AnnotationKind::Arrow { end, .. } => {
                            *end = pt;
                        }
                        AnnotationKind::Stroke { points, .. } => {
                            if self.style.stroke_variant == StrokeVariant::StraightLine || shift {
                                if points.len() >= 2 {
                                    points.truncate(2);
                                    points[1] = pt;
                                }
                            } else if let Some(last) = points.last() {
                                let d2 = (pt.x - last.x).powi(2) + (pt.y - last.y).powi(2);
                                if d2 >= 4.0 {
                                    points.push(pt);
                                }
                            }
                        }
                        _ => {}
                    }
                    self.render_now();
                }
            }
            CanvasDrag::MoveItem { id, last } => {
                let dx = pt.x - last.x;
                let dy = pt.y - last.y;
                if let Some(item) = self.doc.items.iter_mut().find(|i| i.id == id) {
                    item.translate(dx, dy);
                    self.doc.dirty = self.doc.has_unsaved_edits();
                }
                self.canvas_drag = CanvasDrag::MoveItem { id, last: pt };
                self.render_now();
            }
            CanvasDrag::DragHandle { id, handle } => {
                if let Some(item) = self.doc.items.iter_mut().find(|i| i.id == id) {
                    item.apply_handle_drag(handle, pt);
                    self.doc.dirty = self.doc.has_unsaved_edits();
                }
                self.render_now();
            }
            CanvasDrag::CropMove { last } => {
                if let (Some(c), Some(asset)) = (self.crop_draft, &self.current_asset) {
                    let iw = asset.width as f32;
                    let ih = asset.height as f32;
                    let nx = (c.x + (pt.x - last.x)).clamp(0.0, (iw - c.w).max(0.0));
                    let ny = (c.y + (pt.y - last.y)).clamp(0.0, (ih - c.h).max(0.0));
                    self.crop_draft = Some(RectF {
                        x: nx,
                        y: ny,
                        w: c.w,
                        h: c.h,
                    });
                    self.canvas_drag = CanvasDrag::CropMove { last: pt };
                    self.render_now();
                }
            }
            CanvasDrag::CropResize { handle } => {
                if let (Some(c), Some(asset)) = (self.crop_draft, &self.current_asset) {
                    let iw = asset.width as f32;
                    let ih = asset.height as f32;
                    self.crop_draft = Some(resize_crop_handle(
                        c,
                        handle,
                        pt,
                        self.crop_aspect.ratio(),
                        iw,
                        ih,
                    ));
                    self.render_now();
                }
            }
            CanvasDrag::CropNew { start } => {
                if let Some(asset) = &self.current_asset {
                    let iw = asset.width as f32;
                    let ih = asset.height as f32;
                    self.crop_draft = Some(constrain_crop_rect(
                        PointF {
                            x: start.x.clamp(0.0, iw),
                            y: start.y.clamp(0.0, ih),
                        },
                        PointF {
                            x: pt.x.clamp(0.0, iw),
                            y: pt.y.clamp(0.0, ih),
                        },
                        self.crop_aspect.ratio(),
                        iw,
                        ih,
                    ));
                    self.render_now();
                }
            }
            CanvasDrag::CompareSplit => {
                // P3-3: drag the split-wipe divider — the fraction follows the pointer x,
                // clamped so both sides keep a sliver; the renderer repaints the same frame.
                let (vw, _) = self.canvas_size();
                let split = compare::split_from_pointer_x(x as f32, vw);
                if let Some(c) = self.compare.as_mut() {
                    if (c.split - split).abs() > 1e-4 {
                        c.split = split;
                        let spec = CompareSpec {
                            mode: c.mode,
                            split,
                        };
                        if let Some(renderer) = self.renderer.as_mut() {
                            renderer.set_compare(Some(spec));
                        }
                        self.render_now();
                    }
                }
            }
            CanvasDrag::None => {}
        }
        self.apply_canvas_cursor(x, y);
    }

    fn handle_canvas_mouseup(&mut self) {
        let drag = std::mem::replace(&mut self.canvas_drag, CanvasDrag::None);
        if matches!(drag, CanvasDrag::None) {
            return;
        }
        unsafe {
            let _ = ReleaseCapture();
        }
        if let CanvasDrag::StitchHold { .. } = drag {
            self.clear_long_press_ring();
            if self.paste_overlay.is_none() {
                unsafe {
                    let _ = KillTimer(self.hwnd, PASTE_ANIM_TIMER_ID);
                }
            }
            self.render_now();
            self.refresh_cursor_at_pointer();
            return;
        }
        if let CanvasDrag::PasteDrag { .. } = drag {
            let snap_edge = self.paste_overlay.as_ref().and_then(|ov| ov.hovered_edge);
            if let Some(edge) = snap_edge {
                self.begin_paste_stitch_commit(edge);
            } else {
                self.sync_paste_overlay_renderer();
                self.render_now();
            }
            self.refresh_cursor_at_pointer();
            return;
        }
        if let CanvasDrag::DrawNew { .. } = drag {
            if let Some(draft) = self.draft_item.take() {
                let valid = match &draft.kind {
                    AnnotationKind::RectBox { rect, .. } | AnnotationKind::Mosaic { rect, .. } => {
                        rect.w >= 4.0 && rect.h >= 4.0
                    }
                    AnnotationKind::Arrow { start, end, .. } => {
                        ((end.x - start.x).powi(2) + (end.y - start.y).powi(2)).sqrt() >= 6.0
                    }
                    AnnotationKind::Stroke { points, .. } => points.len() >= 2,
                    AnnotationKind::Text { .. } | AnnotationKind::Callout { .. } => true,
                };
                if valid {
                    self.doc.add_item(draft.kind);
                }
                self.render_now();
                self.push_ui_state(None);
            }
        } else {
            self.push_ui_state(None);
        }
        self.refresh_cursor_at_pointer();
    }

    /// Resolves the appropriate canvas cursor for the current drag or hover state at client
    /// pixel `(x, y)` (caller guarantees `(x, y)` is outside WebView UI hit regions when
    /// not actively dragging).
    fn resolve_canvas_cursor(&self, x: i32, y: i32) -> CanvasCursor {
        let rot = self.doc.rotation_quarter;
        let flip = self.doc.flip_h;
        match &self.canvas_drag {
            CanvasDrag::Pan | CanvasDrag::PasteDrag { .. } | CanvasDrag::MoveItem { .. } => {
                return CanvasCursor::Move;
            }
            CanvasDrag::StitchHold { .. } => return CanvasCursor::Hand,
            CanvasDrag::CropMove { .. } => return CanvasCursor::Move,
            CanvasDrag::CropResize { handle } => return crop_handle_cursor(*handle, rot, flip),
            CanvasDrag::CropNew { .. } | CanvasDrag::DrawNew { .. } => return CanvasCursor::Cross,
            CanvasDrag::DragHandle { handle, .. } => return handle_kind_cursor(*handle, rot, flip),
            CanvasDrag::CompareSplit => return CanvasCursor::SizeWE,
            CanvasDrag::None => {}
        }

        if let Some(c) = self.compare.as_ref() {
            if c.mode == CompareMode::Split {
                let (vw, _) = self.canvas_size();
                if compare::split_hit(x as f32, vw, c.split, compare::SPLIT_HANDLE_HIT_RADIUS) {
                    return CanvasCursor::SizeWE;
                }
            }
        }
        if self.eyedropper {
            return CanvasCursor::Cross;
        }
        let dpi = self.webview.borrow().dpi_scale();
        if (y as f32 / dpi) <= 56.0 || self.current_asset.is_none() {
            return CanvasCursor::Arrow;
        }
        let Some(asset) = self.current_asset.as_ref() else {
            return CanvasCursor::Arrow;
        };
        let Some(pt) = self.renderer.as_ref().map(|renderer| {
            renderer.screen_to_image(x as f32, y as f32, &self.view, &self.doc, self.mode)
        }) else {
            return CanvasCursor::Arrow;
        };
        let tol = (12.0 / self.view.zoom.max(0.1)).clamp(4.0, 48.0);

        if let Some(ov) = self.paste_overlay.as_ref() {
            if ov.commit.is_some() {
                return CanvasCursor::Arrow;
            }
            let (_, ov_rect) = self.paste_overlay_bounds(ov);
            if ov_rect.contains(pt, tol * 0.5) {
                return CanvasCursor::Move;
            }
            return CanvasCursor::Hand;
        }

        match self.mode {
            EditorMode::View => {
                if !self.view.fit_mode
                    || !can_begin_native_window_drag(self.fullscreen.is_some())
                    || self.hit_test_stitched_tile(x, y).is_some()
                {
                    CanvasCursor::Hand
                } else {
                    CanvasCursor::Arrow
                }
            }
            EditorMode::Crop => {
                let c = self.crop_draft.unwrap_or(RectF {
                    x: 0.0,
                    y: 0.0,
                    w: asset.width as f32,
                    h: asset.height as f32,
                });
                if let Some(handle) = hit_test_crop_handle(c, pt, tol) {
                    crop_handle_cursor(handle, rot, flip)
                } else if c.contains(pt, 0.0) {
                    CanvasCursor::Move
                } else {
                    CanvasCursor::Cross
                }
            }
            EditorMode::Annotate => {
                if let Some((_, handle)) = self.doc.hit_test_handle(pt, tol * 1.2) {
                    return handle_kind_cursor(handle, rot, flip);
                }
                match self.tool {
                    ToolKind::Select => {
                        if self.doc.hit_test_item(pt, tol).is_some() {
                            CanvasCursor::Move
                        } else {
                            CanvasCursor::Arrow
                        }
                    }
                    ToolKind::Text => CanvasCursor::IBeam,
                    ToolKind::RectBox
                    | ToolKind::Arrow
                    | ToolKind::Mosaic
                    | ToolKind::Stroke
                    | ToolKind::Callout => CanvasCursor::Cross,
                }
            }
        }
    }

    fn apply_canvas_cursor(&self, x: i32, y: i32) {
        let cursor = self.resolve_canvas_cursor(x, y);
        set_native_cursor(cursor);
    }

    fn refresh_cursor_at_pointer(&self) {
        unsafe {
            let mut pt = POINT::default();
            if GetCursorPos(&mut pt).is_ok() {
                let _ = windows::Win32::Graphics::Gdi::ScreenToClient(self.hwnd, &mut pt);
                let mut rc = RECT::default();
                if GetClientRect(self.hwnd, &mut rc).is_ok()
                    && pt.x >= rc.left
                    && pt.x < rc.right
                    && pt.y >= rc.top
                    && pt.y < rc.bottom
                {
                    if matches!(self.canvas_drag, CanvasDrag::None)
                        && self.webview.borrow().is_point_in_ui(pt.x, pt.y)
                    {
                        if let Some(hcur) = self.webview.borrow().cursor() {
                            SetCursor(hcur);
                        }
                    } else {
                        self.apply_canvas_cursor(pt.x, pt.y);
                    }
                }
            }
        }
    }
}

fn union_rect(a: RectF, b: RectF) -> RectF {
    let x1 = a.x.min(b.x);
    let y1 = a.y.min(b.y);
    let x2 = a.right().max(b.right());
    let y2 = a.bottom().max(b.bottom());
    RectF {
        x: x1,
        y: y1,
        w: (x2 - x1).max(1.0),
        h: (y2 - y1).max(1.0),
    }
}

/// Computes the initial floating position for a pasted image over the base image.
/// Uses a gentle diagonal cascade offset so even two identical-size screenshots immediately
/// reveal the original image underneath, while staying safely inside the edge-snap deadzone.
fn initial_paste_overlay_pos(base_w: f32, base_h: f32, ov_w: f32, ov_h: f32) -> (f32, f32) {
    let cascade_x = (base_w * 0.08).min(88.0);
    let cascade_y = (base_h * 0.08).min(88.0);
    (
        (base_w - ov_w) * 0.5 + cascade_x,
        (base_h - ov_h) * 0.5 + cascade_y,
    )
}

/// Computes the pan offset `(pan_x, pan_y)` for the remaining base canvas after detaching
/// a tile from a stitched canvas so every pixel stays at the exact same screen coordinates.
#[allow(clippy::too_many_arguments)]
fn restitch_zero_jump_pan(
    old_w: f32,
    old_h: f32,
    rem_origin_x: f32,
    rem_origin_y: f32,
    rem_w: f32,
    rem_h: f32,
    zoom: f32,
    old_pan_x: f32,
    old_pan_y: f32,
) -> (f32, f32) {
    let old_cx = old_w * 0.5;
    let old_cy = old_h * 0.5;
    let rem_cx = rem_origin_x + rem_w * 0.5;
    let rem_cy = rem_origin_y + rem_h * 0.5;
    (
        old_pan_x + (rem_cx - old_cx) * zoom,
        old_pan_y + (rem_cy - old_cy) * zoom,
    )
}

fn frame_has_any_alpha(frame: &DecodedFrame) -> bool {
    frame
        .pixels_pbgra
        .as_chunks::<4>()
        .0
        .iter()
        .any(|px| px[3] < 255)
}

fn orient_resize_cursor(
    mut cursor: CanvasCursor,
    rotation_quarter: u8,
    flip_h: bool,
) -> CanvasCursor {
    if flip_h {
        cursor = match cursor {
            CanvasCursor::SizeNWSE => CanvasCursor::SizeNESW,
            CanvasCursor::SizeNESW => CanvasCursor::SizeNWSE,
            other => other,
        };
    }
    if rotation_quarter % 2 == 1 {
        cursor = match cursor {
            CanvasCursor::SizeNWSE => CanvasCursor::SizeNESW,
            CanvasCursor::SizeNESW => CanvasCursor::SizeNWSE,
            CanvasCursor::SizeNS => CanvasCursor::SizeWE,
            CanvasCursor::SizeWE => CanvasCursor::SizeNS,
            other => other,
        };
    }
    cursor
}

fn handle_kind_cursor(handle: HandleKind, rotation_quarter: u8, flip_h: bool) -> CanvasCursor {
    let base = match handle {
        HandleKind::TopLeft | HandleKind::BottomRight => CanvasCursor::SizeNWSE,
        HandleKind::TopRight | HandleKind::BottomLeft => CanvasCursor::SizeNESW,
        HandleKind::Top | HandleKind::Bottom => CanvasCursor::SizeNS,
        HandleKind::Left | HandleKind::Right => CanvasCursor::SizeWE,
        HandleKind::ArrowStart | HandleKind::ArrowEnd => CanvasCursor::Move,
    };
    orient_resize_cursor(base, rotation_quarter, flip_h)
}

fn crop_handle_cursor(handle: CropHandle, rotation_quarter: u8, flip_h: bool) -> CanvasCursor {
    let base = match handle {
        CropHandle::TopLeft | CropHandle::BottomRight => CanvasCursor::SizeNWSE,
        CropHandle::TopRight | CropHandle::BottomLeft => CanvasCursor::SizeNESW,
        CropHandle::Top | CropHandle::Bottom => CanvasCursor::SizeNS,
        CropHandle::Left | CropHandle::Right => CanvasCursor::SizeWE,
    };
    orient_resize_cursor(base, rotation_quarter, flip_h)
}

fn set_native_cursor(cursor: CanvasCursor) {
    let id = match cursor {
        CanvasCursor::Arrow => IDC_ARROW,
        CanvasCursor::Hand => IDC_HAND,
        CanvasCursor::Move => IDC_SIZEALL,
        CanvasCursor::Cross => IDC_CROSS,
        CanvasCursor::IBeam => IDC_IBEAM,
        CanvasCursor::SizeNWSE => IDC_SIZENWSE,
        CanvasCursor::SizeNESW => IDC_SIZENESW,
        CanvasCursor::SizeNS => IDC_SIZENS,
        CanvasCursor::SizeWE => IDC_SIZEWE,
    };
    unsafe {
        let cur = LoadCursorW(None, id).unwrap_or_default();
        SetCursor(cur);
    }
}

fn hit_test_crop_handle(c: RectF, pt: PointF, tol: f32) -> Option<CropHandle> {
    let corners = [
        (CropHandle::TopLeft, PointF { x: c.x, y: c.y }),
        (
            CropHandle::TopRight,
            PointF {
                x: c.right(),
                y: c.y,
            },
        ),
        (
            CropHandle::BottomLeft,
            PointF {
                x: c.x,
                y: c.bottom(),
            },
        ),
        (
            CropHandle::BottomRight,
            PointF {
                x: c.right(),
                y: c.bottom(),
            },
        ),
    ];
    let corner_r = tol * 1.6;
    for (handle, cp) in corners {
        if ((pt.x - cp.x).powi(2) + (pt.y - cp.y).powi(2)).sqrt() <= corner_r {
            return Some(handle);
        }
    }
    let edge_tol = tol * 1.1;
    if (pt.y - c.y).abs() <= edge_tol && pt.x >= c.x && pt.x <= c.right() {
        return Some(CropHandle::Top);
    }
    if (pt.y - c.bottom()).abs() <= edge_tol && pt.x >= c.x && pt.x <= c.right() {
        return Some(CropHandle::Bottom);
    }
    if (pt.x - c.x).abs() <= edge_tol && pt.y >= c.y && pt.y <= c.bottom() {
        return Some(CropHandle::Left);
    }
    if (pt.x - c.right()).abs() <= edge_tol && pt.y >= c.y && pt.y <= c.bottom() {
        return Some(CropHandle::Right);
    }
    None
}

fn resize_crop_handle(
    c: RectF,
    handle: CropHandle,
    pt: PointF,
    aspect: Option<f32>,
    img_w: f32,
    img_h: f32,
) -> RectF {
    let px = pt.x.clamp(0.0, img_w);
    let py = pt.y.clamp(0.0, img_h);
    match handle {
        CropHandle::TopLeft
        | CropHandle::TopRight
        | CropHandle::BottomLeft
        | CropHandle::BottomRight => {
            let anchor = match handle {
                CropHandle::TopLeft => PointF {
                    x: c.right(),
                    y: c.bottom(),
                },
                CropHandle::TopRight => PointF {
                    x: c.x,
                    y: c.bottom(),
                },
                CropHandle::BottomLeft => PointF {
                    x: c.right(),
                    y: c.y,
                },
                _ => PointF { x: c.x, y: c.y },
            };
            constrain_crop_rect(anchor, PointF { x: px, y: py }, aspect, img_w, img_h)
        }
        CropHandle::Top | CropHandle::Bottom => {
            let (y1, y2) = if handle == CropHandle::Top {
                (py.min(c.bottom() - 4.0), c.bottom())
            } else {
                (c.y, py.max(c.y + 4.0))
            };
            let h = (y2 - y1).max(4.0);
            if let Some(ratio) = aspect {
                let cx = c.x + c.w * 0.5;
                let w = (h * ratio).clamp(4.0, img_w);
                let actual_h = (w / ratio).clamp(4.0, img_h);
                let top = if handle == CropHandle::Top {
                    (c.bottom() - actual_h).clamp(0.0, img_h)
                } else {
                    c.y.clamp(0.0, (img_h - actual_h).max(0.0))
                };
                RectF {
                    x: (cx - w * 0.5).clamp(0.0, (img_w - w).max(0.0)),
                    y: top,
                    w,
                    h: actual_h,
                }
                .clamp_to_image(img_w, img_h)
            } else {
                RectF {
                    x: c.x,
                    y: y1,
                    w: c.w,
                    h,
                }
                .clamp_to_image(img_w, img_h)
            }
        }
        CropHandle::Left | CropHandle::Right => {
            let (x1, x2) = if handle == CropHandle::Left {
                (px.min(c.right() - 4.0), c.right())
            } else {
                (c.x, px.max(c.x + 4.0))
            };
            let w = (x2 - x1).max(4.0);
            if let Some(ratio) = aspect {
                let cy = c.y + c.h * 0.5;
                let h = (w / ratio).clamp(4.0, img_h);
                let actual_w = (h * ratio).clamp(4.0, img_w);
                let left = if handle == CropHandle::Left {
                    (c.right() - actual_w).clamp(0.0, img_w)
                } else {
                    c.x.clamp(0.0, (img_w - actual_w).max(0.0))
                };
                RectF {
                    x: left,
                    y: (cy - h * 0.5).clamp(0.0, (img_h - h).max(0.0)),
                    w: actual_w,
                    h,
                }
                .clamp_to_image(img_w, img_h)
            } else {
                RectF {
                    x: x1,
                    y: c.y,
                    w,
                    h: c.h,
                }
                .clamp_to_image(img_w, img_h)
            }
        }
    }
}

fn constrain_crop_rect(
    anchor: PointF,
    cur: PointF,
    aspect: Option<f32>,
    img_w: f32,
    img_h: f32,
) -> RectF {
    let mut dx = cur.x - anchor.x;
    let mut dy = cur.y - anchor.y;
    if let Some(ratio) = aspect {
        let sx = if dx >= 0.0 { 1.0 } else { -1.0 };
        let sy = if dy >= 0.0 { 1.0 } else { -1.0 };
        let adx = dx.abs().max(4.0);
        let ady = (adx / ratio).max(4.0);
        dx = sx * adx;
        dy = sy * ady;
    }
    RectF::from_points(
        anchor,
        PointF {
            x: (anchor.x + dx).clamp(0.0, img_w),
            y: (anchor.y + dy).clamp(0.0, img_h),
        },
    )
    .clamp_to_image(img_w, img_h)
}

/// Computes where and how large the window should open for an image, in physical pixels.
///
/// work (left, top, right, bottom) is the work area of the monitor the window sits on in
/// physical pixels and dpi is that monitor's effective DPI. One image pixel maps to one
/// logical (96-DPI) pixel, so the same 800×600 picture opens at 800×600 on a 100% display
/// and at 1200×900 on a 150% display instead of looking tiny. The result never exceeds 84%
/// of the work area, never upscales past 1:1 logical, keeps the 640×440 logical minimum
/// (shrunk when the work area is smaller) and is centred inside the work area.
fn fit_window_rect(
    img_w: u32,
    img_h: u32,
    work: (i32, i32, i32, i32),
    dpi: u32,
) -> (i32, i32, i32, i32) {
    let (left, top, right, bottom) = work;
    let work_w = (right - left).max(1) as f64;
    let work_h = (bottom - top).max(1) as f64;
    let dpi_scale = (dpi.max(96) as f64) / 96.0;
    let max_w = (work_w * 0.84).floor().max(1.0);
    let max_h = (work_h * 0.84).floor().max(1.0);
    let desired_w = (img_w.max(1) as f64) * dpi_scale;
    let desired_h = (img_h.max(1) as f64) * dpi_scale;
    let fit = (max_w / desired_w).min(max_h / desired_h).min(1.0);
    let min_w = (640.0 * dpi_scale).min(max_w);
    let min_h = (440.0 * dpi_scale).min(max_h);
    let win_w = (desired_w * fit).max(min_w).min(max_w).round() as i32;
    let win_h = (desired_h * fit).max(min_h).min(max_h).round() as i32;
    let x = left + (work_w.round() as i32 - win_w) / 2;
    let y = top + (work_h.round() as i32 - win_h) / 2;
    (x, y, win_w, win_h)
}

/// Format label shown in the meta pill for a freshly saved file (mirrors the decoder's
/// labels: PNG / JPEG / BMP / TIFF …).
fn format_label_for_path(path: &Path) -> String {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "png" => "PNG",
        "jpg" | "jpeg" | "jfif" => "JPEG",
        "bmp" => "BMP",
        "tif" | "tiff" => "TIFF",
        "gif" => "GIF",
        "webp" => "WebP",
        "ico" => "ICO",
        _ => "PNG",
    }
    .to_string()
}

pub fn run(initial_path: Option<PathBuf>, bench_mode: bool) -> Result<(), String> {
    let startup_instant = Instant::now();
    let config = AppConfig::load();

    if config.single_instance
        && !bench_mode
        && single_instance::try_forward_to_existing(initial_path.as_deref())
    {
        return Ok(());
    }

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // The UI thread needs OLE (not plain CoInitializeEx): RegisterDragDrop below
        // fails with E_OUTOFMEMORY (0x8007000E) unless OleInitialize has run on this
        // thread, which silently disabled the hover drop overlay on real machines.
        // OleInitialize also initializes COM as STA, so CoCreateInstance for the
        // shell dialogs keeps working unchanged. Paired with OleUninitialize on exit.
        let _ = OleInitialize(None);
    }

    let (decode_tx, decode_rx) = mpsc::channel::<DecodeResultMsg>();
    let (preload_tx, preload_rx) = mpsc::channel::<PreloadResultMsg>();
    let (svg_tx, svg_rx) = mpsc::channel::<SvgRerasterMsg>();
    let (folder_tx, folder_rx) = mpsc::channel::<FolderScanResult>();
    let (external_tx, external_rx) = mpsc::channel::<Option<PathBuf>>();
    let (update_tx, update_rx) = mpsc::channel::<UpdateEvent>();
    let (thumb_tx, thumb_rx) = mpsc::channel::<ThumbResultMsg>();
    let (compare_tx, compare_rx) = mpsc::channel::<CompareResultMsg>();
    let (stitch_tx, stitch_rx) = mpsc::channel::<StitchResultMsg>();
    let (stitch_add_tx, stitch_add_rx) = mpsc::channel::<StitchAddMsg>();
    let (paste_stitch_tx, paste_stitch_rx) = mpsc::channel::<PasteStitchResultMsg>();
    // P3-1: the startup decode is stamped with the first load sequence number.
    let load_seq = LoadSeq::default();

    let pending_initial = initial_path.filter(|p| p.exists());
    let mut initial_decode_handle = None;
    if let Some(path) = pending_initial.clone() {
        let gen_id = load_seq.issue();
        let tx = decode_tx.clone();
        initial_decode_handle = Some(std::thread::spawn(move || {
            let result = decode::decode_image(&path);
            let _ = tx.send(DecodeResultMsg {
                gen_id,
                path,
                result,
            });
        }));
    }

    let hinstance =
        unsafe { GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW failed: {e}"))? };
    let class_name = w!("GlassViewWindowClass");

    let app_icon =
        unsafe { LoadIconW(hinstance, PCWSTR(std::ptr::dangling::<u16>())).unwrap_or_default() };
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinstance.into(),
        hIcon: app_icon,
        hIconSm: app_icon,
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
        lpszClassName: class_name,
        ..Default::default()
    };

    unsafe {
        if RegisterClassExW(&wc) == 0 {
            return Err("RegisterClassExW failed".to_string());
        }
    }

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_ACCEPTFILES,
            class_name,
            w!("GlassView · 琉璃看图"),
            WS_POPUP | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX,
            200,
            120,
            960,
            640,
            None,
            None,
            hinstance,
            None,
        )
        .map_err(|e| format!("CreateWindowExW failed: {e}"))?
    };

    unsafe {
        DragAcceptFiles(hwnd, true);
    }
    // OLE drop target for hover feedback (DragEnter/DragLeave). If registration fails the
    // legacy WM_DROPFILES path above still handles drops, just without the hover overlay.
    let drop_target: Option<IDropTarget> = unsafe {
        let target: IDropTarget = FileDropTarget { hwnd }.into();
        if RegisterDragDrop(hwnd, &target).is_ok() {
            Some(target)
        } else {
            None
        }
    };

    let light_theme = match config.theme_mode {
        ThemeMode::Light => true,
        ThemeMode::Dark => false,
        ThemeMode::System => is_windows_light_theme(),
    };
    // P1-2: Win11 DWM system acrylic → Win10 legacy acrylic tint → semi-transparent solid.
    let _ = apply_window_backdrop(hwnd, light_theme);

    let mut renderer = Renderer::new(
        hwnd,
        light_theme,
        config.window_opacity,
        config.blur_radius as f32,
    )?;
    renderer.bg_plate = config.bg_plate;
    // P3-1: the persisted pixel-grid toggle must be live from the very first frame (a
    // restart with pixel_grid=false must not draw the grid until something re-applies it).
    renderer.pixel_grid = config.pixel_grid;
    let dpi_scale = unsafe { GetDpiForWindow(hwnd).max(96) as f32 / 96.0 };
    let webview = WebViewHost::new(dpi_scale);

    single_instance::spawn_pipe_listener(hwnd, external_tx, WM_APP_EXTERNAL_OPEN);
    updater::apply::spawn_graceful_shutdown_listener(hwnd, WM_APP_GRACEFUL_SHUTDOWN);

    let mut config = config;
    let pending_onboarding = !config.onboarding_completed && !bench_mode;
    let mut pending_post_update_from: Option<String> = None;
    if !bench_mode {
        if !config.last_seen_version.is_empty()
            && is_newer_version(&config.last_seen_version, APP_VERSION)
        {
            pending_post_update_from = Some(config.last_seen_version.clone());
            config.last_seen_version = APP_VERSION.to_string();
            config.dismissed_update_version.clear();
            config.save();
            // Clean up cached installer files left over from the completed upgrade.
            update_flow::cleanup_update_cache(None);
        } else if config.last_seen_version.is_empty() && config.onboarding_completed {
            config.last_seen_version = APP_VERSION.to_string();
            config.save();
        }
    }

    let auto_check_updates = config.auto_check_updates;
    let state = Box::new(AppState {
        hwnd,
        startup_instant,
        bench_mode,
        first_frame_reported: false,
        config,
        renderer: Some(renderer),
        renderer_recoveries: 0,
        renderer_retry_armed: false,
        webview,
        view: ViewTransform::default(),
        current_path: None,
        current_asset: None,
        current_frame_idx: 0,
        anim_playing: false,
        folder_nav: FolderNav::empty(),
        nav_direction: 1,
        preload: PreloadCache::new(),
        order_epoch: 0,
        fullscreen: None,
        fullscreen_normal_rect: None,
        slideshow: Slideshow::stopped(),
        load_seq,
        load_hint: LoadingHint::default(),
        eyedropper: false,
        eyedropper_hud_visible: false,
        decode_tx,
        decode_rx,
        preload_tx,
        preload_rx,
        svg_tx,
        svg_rx,
        folder_tx,
        folder_rx,
        folder_scan_seq: 0,
        external_rx,
        update_tx,
        update_rx,
        update_job: None,
        available_update: None,
        update_busy: false,
        update_cancel: Arc::new(AtomicBool::new(false)),
        update_status_line: "官方更新源：GitHub Releases".to_string(),
        pending_post_update_from,
        pending_onboarding,
        onboarding_active: false,
        pinned: false,
        ui_mouse_captured: false,
        last_mouse: POINT::default(),
        webview_mounted: false,
        codec_missing: None,
        mode: EditorMode::View,
        tool: ToolKind::RectBox,
        style: ToolStyle::default(),
        doc: AnnotationDocument::default(),
        draft_item: None,
        crop_draft: None,
        crop_aspect: CropAspect::Free,
        canvas_drag: CanvasDrag::None,
        pending_text_pos: None,
        ime_active: false,
        pending_nav: None,
        glass_regions_css: Vec::new(),
        glass_rects_phys: Vec::new(),
        drop_target,
        thumb_cache: HashMap::new(),
        thumb_order: Vec::new(),
        thumb_pending: HashMap::new(),
        thumb_tx,
        thumb_rx,
        context_menu_open: false,
        popover_open: false,
        native_modal_open: false,
        pending_recycle: None,
        pending_static_save: None,
        after_save_nav: None,
        compare: None,
        default_apps_await_until_ms: 0,
        default_apps_saw_other_focus: false,
        compare_seq: 0,
        compare_tx,
        compare_rx,
        decode_scheduler: TaskScheduler::new(2, 4),
        preload_scheduler: TaskScheduler::new(1, 2),
        thumb_scheduler: TaskScheduler::new(2, 64),
        svg_scheduler: TaskScheduler::new(1, 2),
        compare_scheduler: TaskScheduler::new(1, 2),
        stitch_scheduler: TaskScheduler::new(1, 2),
        stitch_add_scheduler: TaskScheduler::new(1, 2),
        io_scheduler: TaskScheduler::new(1, 8),
        stitch: None,
        stitch_seq: 0,
        stitch_tx,
        stitch_rx,
        stitch_add_tx,
        stitch_add_rx,
        paste_overlay: None,
        paste_stitch_seq: 0,
        paste_stitch_tx,
        paste_stitch_rx,
        stitched_session: None,
        context_menu_tile: None,
    });
    let state_ptr = Box::into_raw(state);

    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED,
        );
    }

    if let Some(handle) = initial_decode_handle {
        let _ = handle.join();
        unsafe {
            let st = &mut *state_ptr;
            while let Ok(msg) = st.decode_rx.try_recv() {
                st.apply_decoded(msg);
            }
            if !st.webview_mounted {
                let _ = PostMessageW(hwnd, WM_APP_MOUNT_WEBVIEW, WPARAM(0), LPARAM(0));
            }
            if let Some(path) = pending_initial {
                st.spawn_folder_scan(path);
            }
        }
    } else {
        unsafe {
            let st = &mut *state_ptr;
            st.render_now();
            let _ = PostMessageW(hwnd, WM_APP_MOUNT_WEBVIEW, WPARAM(0), LPARAM(0));
        }
    }

    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        // Zero cold-start overhead: delay first background silent update check by ~60 s
        // (and defer completely while first-run onboarding is pending).
        if auto_check_updates && !bench_mode && !pending_onboarding {
            let _ = SetTimer(hwnd, UPDATE_DELAY_TIMER_ID, UPDATE_STARTUP_DELAY_MS, None);
        }
    }

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = Box::from_raw(state_ptr);
        OleUninitialize();
    }

    Ok(())
}

fn mount_webview_overlay(state: &mut AppState) {
    if state.webview_mounted {
        return;
    }
    // A device-loss rebuild in progress leaves no visual tree to host the overlay yet; the
    // rebuild posts WM_APP_MOUNT_WEBVIEW again once the fresh renderer exists.
    let Some(visual) = state
        .renderer
        .as_ref()
        .map(|renderer| renderer.webview_visual.clone())
    else {
        return;
    };
    state.webview_mounted = true;
    let hwnd = state.hwnd;
    let wv_rc = state.webview.clone();
    let state_raw = state as *mut AppState as usize;

    WebViewHost::init_async(wv_rc, hwnd, visual, move |action| unsafe {
        let st = &mut *(state_raw as *mut AppState);
        st.handle_ui_action(action);
    });
}

// ---------------------------------------------------------------------------
// P1-2: window backdrop material — Win11 DWM acrylic → Win10 legacy acrylic → solid
// ---------------------------------------------------------------------------

/// Build number where `DWMWA_SYSTEMBACKDROP_TYPE` (DWM system backdrop / acrylic) shipped:
/// Windows 11 22H2 (build 22621). Windows 10 only has the legacy accent API.
const DWM_SYSTEM_BACKDROP_MIN_BUILD: u32 = 22621;
/// `WCA_ACCENT_POLICY` from uxtheme.h (undocumented, unchanged since Windows 10 1607).
const WCA_ACCENT_POLICY: u32 = 19;
/// `ACCENT_ENABLE_ACRYLICBLURBEHIND` — acrylic blur behind the window (Windows 10 1803+).
const ACCENT_ENABLE_ACRYLICBLURBEHIND: u32 = 4;
/// `ACCENT_DISABLED` — clears any accent policy previously applied to the window.
const ACCENT_DISABLED: u32 = 0;

/// `ACCENT_POLICY` (uxtheme.h).
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct AccentPolicy {
    accent_state: u32,
    accent_flags: u32,
    /// `AABBGGRR` — tint painted over the blurred backdrop.
    gradient_color: u32,
    animation_id: u32,
}

/// `WINDOWCOMPOSITIONATTRIBDATA` (uxtheme.h).
#[repr(C)]
struct WindowCompositionAttribData {
    attrib: u32,
    data: *mut c_void,
    size: usize,
}

/// Options for `GLASSVIEW_FORCE_BACKDROP`, used to exercise every fallback on one machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackdropOverride {
    Dwm,
    LegacyAcrylic,
    Solid,
}

/// Which backdrop material the window actually ended up using.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackdropStrategy {
    /// Win11 22H2+: `DWMWA_SYSTEMBACKDROP_TYPE = DWMSBT_TRANSIENTWINDOW` (DWM acrylic).
    DwmSystemBackdrop,
    /// Win10: `SetWindowCompositionAttribute(ACCENT_ENABLE_ACRYLICBLURBEHIND)` + theme tint.
    LegacyAcrylic,
    /// Both APIs unavailable/failed: nothing extra applied — the canvas keeps drawing its own
    /// semi-transparent solid substrate, which composites cleanly over the desktop (lossless).
    SemiTransparentSolid,
}

impl BackdropStrategy {
    pub fn label(self) -> &'static str {
        match self {
            BackdropStrategy::DwmSystemBackdrop => "dwm-acrylic",
            BackdropStrategy::LegacyAcrylic => "legacy-acrylic",
            BackdropStrategy::SemiTransparentSolid => "semi-transparent-solid",
        }
    }
}

/// `DWMWA_SYSTEMBACKDROP_TYPE` only exists on Windows 11 22H2 (build 22621) and newer.
pub fn supports_dwm_system_backdrop(build: u32) -> bool {
    build >= DWM_SYSTEM_BACKDROP_MIN_BUILD
}

/// Parses `GLASSVIEW_FORCE_BACKDROP` (`dwm` | `legacy` | `solid`); unknown values are ignored.
pub fn parse_backdrop_override(value: Option<&str>) -> Option<BackdropOverride> {
    match value?.trim().to_ascii_lowercase().as_str() {
        "dwm" => Some(BackdropOverride::Dwm),
        "legacy" | "acrylic" | "win10" => Some(BackdropOverride::LegacyAcrylic),
        "solid" | "none" => Some(BackdropOverride::Solid),
        _ => None,
    }
}

/// The backdrop backends to try, in order, for this OS build and override. Every list ends in
/// `SemiTransparentSolid`, which cannot fail (it is the canvas's own translucent substrate).
pub fn backdrop_candidates(build: u32, force: Option<BackdropOverride>) -> Vec<BackdropStrategy> {
    use BackdropStrategy::*;
    match force {
        Some(BackdropOverride::Solid) => vec![SemiTransparentSolid],
        Some(BackdropOverride::LegacyAcrylic) => vec![LegacyAcrylic, SemiTransparentSolid],
        Some(BackdropOverride::Dwm) => {
            vec![DwmSystemBackdrop, LegacyAcrylic, SemiTransparentSolid]
        }
        None if supports_dwm_system_backdrop(build) => {
            vec![DwmSystemBackdrop, LegacyAcrylic, SemiTransparentSolid]
        }
        None => vec![LegacyAcrylic, SemiTransparentSolid],
    }
}

/// Acrylic tint (`AABBGGRR`) for the legacy accent API, derived from the same obsidian /
/// alabaster substrate colours the canvas draws itself: dark #0E1118, light #EDF2FA at 80%.
pub fn acrylic_tint(light_theme: bool) -> u32 {
    if light_theme {
        // A=0xCC, RGB(0xED, 0xF2, 0xFA) → 0xCCFAF2ED
        0xCCFA_F2ED
    } else {
        // A=0xCC, RGB(0x0E, 0x11, 0x18) → 0xCC18110E
        0xCC18_110E
    }
}

/// Tries each candidate in order and returns the first strategy whose API call succeeded.
/// `SemiTransparentSolid` always succeeds (it needs no API at all).
pub fn pick_backdrop(
    candidates: &[BackdropStrategy],
    mut try_dwm: impl FnMut() -> bool,
    mut try_legacy: impl FnMut() -> bool,
) -> BackdropStrategy {
    for candidate in candidates {
        let applied = match candidate {
            BackdropStrategy::DwmSystemBackdrop => try_dwm(),
            BackdropStrategy::LegacyAcrylic => try_legacy(),
            BackdropStrategy::SemiTransparentSolid => {
                return BackdropStrategy::SemiTransparentSolid
            }
        };
        if applied {
            return *candidate;
        }
    }
    BackdropStrategy::SemiTransparentSolid
}

/// Calls `user32!SetWindowCompositionAttribute(WCA_ACCENT_POLICY, policy)`, resolved at run
/// time so the binary still loads on systems without the export.
fn set_window_composition_accent(hwnd: HWND, policy: &AccentPolicy) -> bool {
    unsafe {
        let Ok(user32) = GetModuleHandleW(w!("user32.dll")) else {
            return false;
        };
        let Some(proc) = GetProcAddress(user32, s!("SetWindowCompositionAttribute")) else {
            return false;
        };
        let set_accent: unsafe extern "system" fn(HWND, *mut WindowCompositionAttribData) -> i32 =
            std::mem::transmute(proc);
        let mut data = WindowCompositionAttribData {
            attrib: WCA_ACCENT_POLICY,
            data: policy as *const AccentPolicy as *mut c_void,
            size: std::mem::size_of::<AccentPolicy>(),
        };
        set_accent(hwnd, &mut data) != 0
    }
}

/// P1-2: applies the best backdrop material this OS offers and reports which one won:
///   1. Win11 22H2+: DWM `DWMWA_SYSTEMBACKDROP_TYPE` acrylic;
///   2. otherwise / if that fails: `SetWindowCompositionAttribute(ACCENT_ENABLE_ACRYLICBLURBEHIND)`
///      with the dark/light tint (`acrylic_tint`);
///   3. if that fails too: `SemiTransparentSolid` — nothing extra is applied and the canvas
///      keeps its own semi-transparent solid substrate (lossless fallback, never an error).
fn apply_window_backdrop(hwnd: HWND, light_theme: bool) -> BackdropStrategy {
    let build = updater::windows_build_number();
    let force = parse_backdrop_override(std::env::var("GLASSVIEW_FORCE_BACKDROP").ok().as_deref());
    let candidates = backdrop_candidates(build, force);
    let dark_mode = !light_theme;

    unsafe {
        let margins = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);

        apply_window_corner_preference(hwnd, false);

        let dark_val: i32 = if dark_mode { 1 } else { 0 };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark_val as *const _ as *const c_void,
            std::mem::size_of_val(&dark_val) as u32,
        );
    }

    // Drop any accent policy left over from an earlier pass (e.g. a theme switch while the
    // legacy acrylic was active); the winning strategy re-applies what it needs.
    let _ = set_window_composition_accent(
        hwnd,
        &AccentPolicy {
            accent_state: ACCENT_DISABLED,
            ..Default::default()
        },
    );

    let strategy = pick_backdrop(
        &candidates,
        || unsafe {
            let backdrop: i32 = 3; // DWMSBT_TRANSIENTWINDOW (Acrylic)
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE,
                &backdrop as *const _ as *const c_void,
                std::mem::size_of_val(&backdrop) as u32,
            )
            .is_ok()
        },
        || {
            let policy = AccentPolicy {
                accent_state: ACCENT_ENABLE_ACRYLICBLURBEHIND,
                accent_flags: 2, // draw the tint over the whole window
                gradient_color: acrylic_tint(light_theme),
                animation_id: 0,
            };
            set_window_composition_accent(hwnd, &policy)
        },
    );

    match strategy {
        BackdropStrategy::DwmSystemBackdrop => {
            eprintln!(
                "[GlassView] window backdrop: {} (DWM system acrylic, build {build})",
                strategy.label()
            );
        }
        BackdropStrategy::LegacyAcrylic => {
            eprintln!(
                "[GlassView] window backdrop: {} (Win10 accent acrylic, build {build}, tint #{:08X})",
                strategy.label(),
                acrylic_tint(light_theme)
            );
        }
        BackdropStrategy::SemiTransparentSolid => {
            eprintln!(
                "[GlassView] window backdrop: {} (no backdrop API succeeded on build {build}; canvas keeps its own translucent substrate)",
                strategy.label()
            );
        }
    }
    strategy
}

/// Keeps the DWM corner state in sync with the maximize / fullscreen state: rounded corners
/// on a restored window, square corners while maximized (so the maximized client area fills
/// the monitor edge to edge without DWM rounding/clipping its corners) and while borderless
/// fullscreen (P3-2). Safe to call at any time.
fn apply_window_corner_preference(hwnd: HWND, fullscreen: bool) {
    unsafe {
        let maximized = IsZoomed(hwnd).as_bool();
        let corner = if corner_should_round(fullscreen, maximized) {
            DWMWCP_ROUND
        } else {
            DWMWCP_DONOTROUND
        };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const c_void,
            std::mem::size_of_val(&corner) as u32,
        );
    }
}

/// Size in bytes of the given file (0 when the path is missing or unreadable).
fn file_size_of(path: Option<&Path>) -> u64 {
    path.and_then(|p| std::fs::metadata(p).ok())
        .map(|m| m.len())
        .unwrap_or(0)
}

/// P2-1: guard for the `Del` / 移入回收站 action. Only a real file open in View mode may be
/// recycled: a clipboard image has no path, annotate/crop mode uses `Del` to delete the
/// selected annotation instead, and an open IME text box or unsaved-changes modal owns the
/// keystroke. Pure, so the rules are unit tested without a window.
fn can_recycle_current(
    mode: EditorMode,
    has_path: bool,
    ime_active: bool,
    modal_open: bool,
) -> bool {
    mode == EditorMode::View && has_path && !ime_active && !modal_open
}

/// P2-5: what a native `Esc` key press means given what is currently on screen. The modal
/// dialogs (Recycle Bin confirmation, static-rasterization risk) are handled before this
/// and own Esc outright. Layering mirrors the WebView keydown bridge: the View-mode colour
/// eyedropper first (P3-1), then the canvas context menu, then any other dismissible
/// popover (EXIF info / settings / update card / custom color picker), and only when
/// nothing is open does Esc reach the mode shortcuts (cancel crop / leave annotate) or
/// close the window. Pure, so the layering is unit tested.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EscapeTarget {
    /// P3-1: disarm the canvas colour eyedropper (its HUD closes; the window stays open).
    ExitEyedropper,
    /// Close the canvas context menu (host-side flag + UI close script).
    CloseContextMenu,
    /// Ask the WebView to dismiss its top-most popover; the window stays open.
    DismissPopover,
    /// P3-3: leave the dual-image compare (back to normal single-picture viewing).
    ExitCompare,
    /// P3-2: stop the running slideshow (the window / fullscreen stays as it is).
    StopSlideshow,
    /// P3-2: leave borderless fullscreen and restore the window geometry.
    ExitFullscreen,
    /// Nothing is in the way: run the mode's own Esc (View mode closes the window).
    ModeShortcut,
}

/// P3-2: the stage facts that decide whether a slideshow tick may advance. A slideshow
/// never turns pages behind an open popover / context menu / IME / eyedropper / modal, in
/// an editing mode, or on top of unsaved annotation edits — it pauses itself instead.
#[derive(Clone, Copy, Debug)]
struct SlideshowStage {
    view_mode: bool,
    has_image: bool,
    folder_count: usize,
    popover_open: bool,
    context_menu_open: bool,
    ime_active: bool,
    eyedropper: bool,
    dirty: bool,
    modal_open: bool,
    /// P3-3: the fixed A/B compare never advances to another picture — a slideshow
    /// pauses instead of paging out from under the comparison.
    compare_active: bool,
    /// v0.3.0: the stitch dialog is modal; a running slideshow pauses behind it.
    stitch_open: bool,
}

fn slideshow_stage_clear(stage: SlideshowStage) -> bool {
    stage.view_mode
        && stage.has_image
        && stage.folder_count > 1
        && !stage.popover_open
        && !stage.context_menu_open
        && !stage.ime_active
        && !stage.eyedropper
        && !stage.dirty
        && !stage.modal_open
        && !stage.compare_active
        && !stage.stitch_open
}

/// P3-2 + P3-3: layered native Esc. The modal dialogs are handled before this. Layer order:
/// colour eyedropper (P3-1) → canvas context menu → any dismissible popover → dual-image
/// compare (P3-3) → slideshow → fullscreen → mode shortcut (cancel crop / leave annotate /
/// close the window). Only when every flag is clear can Esc reach the window-close shortcut.
fn escape_target(
    context_menu_open: bool,
    popover_open: bool,
    eyedropper_active: bool,
    compare_active: bool,
    slideshow_active: bool,
    fullscreen: bool,
) -> EscapeTarget {
    if eyedropper_active {
        EscapeTarget::ExitEyedropper
    } else if context_menu_open {
        EscapeTarget::CloseContextMenu
    } else if popover_open {
        EscapeTarget::DismissPopover
    } else if compare_active {
        EscapeTarget::ExitCompare
    } else if slideshow_active {
        EscapeTarget::StopSlideshow
    } else if fullscreen {
        EscapeTarget::ExitFullscreen
    } else {
        EscapeTarget::ModeShortcut
    }
}

/// P3-1: the canvas colour eyedropper samples the original pixels under the cursor, so it
/// only makes sense in View mode with a picture on the canvas. Pure, so the guard is unit
/// tested without a window.
fn can_enter_eyedropper(mode: EditorMode, has_image: bool) -> bool {
    mode == EditorMode::View && has_image
}

fn is_windows_light_theme() -> bool {
    let mut val: u32 = 0;
    let mut size: u32 = std::mem::size_of::<u32>() as u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut val as *mut u32 as *mut c_void),
            Some(&mut size),
        )
        .is_ok()
    };
    ok && val != 0
}

fn open_file_dialog(hwnd: HWND) -> Option<PathBuf> {
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let filters = [
            COMDLG_FILTERSPEC {
                pszName: w!("所有支持的图片格式"),
                pszSpec: w!("*.png;*.jpg;*.jpeg;*.webp;*.gif;*.svg;*.svgz;*.bmp;*.tif;*.tiff;*.ico;*.psd;*.tga;*.qoi;*.ppm;*.heic;*.avif;*.dng;*.cr2;*.nef;*.arw"),
            },
            COMDLG_FILTERSPEC {
                pszName: w!("所有文件"),
                pszSpec: w!("*.*"),
            },
        ];
        let _ = dialog.SetFileTypes(&filters);
        dialog.Show(hwnd).ok()?;
        let item = dialog.GetResult().ok()?;
        let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path_str = pwstr.to_string().ok()?;
        windows::Win32::System::Com::CoTaskMemFree(Some(pwstr.0 as *const _));
        Some(PathBuf::from(path_str))
    }
}

fn open_file_dialog_multi(hwnd: HWND) -> Option<Vec<PathBuf>> {
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let filters = [
            COMDLG_FILTERSPEC {
                pszName: w!("所有支持的图片格式"),
                pszSpec: w!("*.png;*.jpg;*.jpeg;*.webp;*.gif;*.svg;*.svgz;*.bmp;*.tif;*.tiff;*.ico;*.psd;*.tga;*.qoi;*.ppm;*.heic;*.avif;*.dng;*.cr2;*.nef;*.arw"),
            },
            COMDLG_FILTERSPEC {
                pszName: w!("所有文件"),
                pszSpec: w!("*.*"),
            },
        ];
        let _ = dialog.SetFileTypes(&filters);
        let options = dialog.GetOptions().ok()?;
        let _ = dialog.SetOptions(options | windows::Win32::UI::Shell::FOS_ALLOWMULTISELECT);
        dialog.Show(hwnd).ok()?;
        let items = dialog.GetResults().ok()?;
        let count = items.GetCount().ok()?;
        let mut paths = Vec::new();
        for index in 0..count {
            let item = items.GetItemAt(index).ok()?;
            let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let path_str = pwstr.to_string().ok()?;
            windows::Win32::System::Com::CoTaskMemFree(Some(pwstr.0 as *const _));
            paths.push(PathBuf::from(path_str));
        }
        if paths.is_empty() {
            None
        } else {
            Some(paths)
        }
    }
}

fn save_file_dialog(hwnd: HWND, current: Option<&Path>) -> Option<PathBuf> {
    unsafe {
        let dialog: IFileSaveDialog =
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let filters = [
            COMDLG_FILTERSPEC {
                pszName: w!("PNG 无损图片 (*.png)"),
                pszSpec: w!("*.png"),
            },
            COMDLG_FILTERSPEC {
                pszName: w!("JPEG 图片 (*.jpg)"),
                pszSpec: w!("*.jpg"),
            },
            // P2-3: WebP export (lossless, pure-Rust image-webp encoder).
            COMDLG_FILTERSPEC {
                pszName: w!("WebP 无损图片 (*.webp)"),
                pszSpec: w!("*.webp"),
            },
            COMDLG_FILTERSPEC {
                pszName: w!("BMP 位图 (*.bmp)"),
                pszSpec: w!("*.bmp"),
            },
        ];
        let _ = dialog.SetFileTypes(&filters);
        let _ = dialog.SetDefaultExtension(w!("png"));
        let suggested = match current.and_then(|p| p.file_stem()).and_then(|s| s.to_str()) {
            Some(stem) => format!("{stem}_edited.png"),
            // Clipboard images have no source name: offer a sensible PNG file name.
            None => format!("{CLIPBOARD_IMAGE_NAME}.png"),
        };
        let suggested = HSTRING::from(suggested);
        let _ = dialog.SetFileName(PCWSTR(suggested.as_ptr()));
        dialog.Show(hwnd).ok()?;
        let item = dialog.GetResult().ok()?;
        let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path_str = pwstr.to_string().ok()?;
        windows::Win32::System::Com::CoTaskMemFree(Some(pwstr.0 as *const _));
        Some(PathBuf::from(path_str))
    }
}

fn current_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn default_apps_summary() -> String {
    let mut glassview = 0usize;
    for ext in [".jpg", ".jpeg", ".png", ".webp", ".bmp", ".gif"] {
        if default_apps::current_handler_executable(ext)
            .as_deref()
            .is_some_and(default_apps::is_glassview_executable)
        {
            glassview += 1;
        }
    }
    match glassview {
        6 => "默认看图器：6/6 项常用格式已设为琉璃看图".to_string(),
        0 => "默认看图器：当前仍为其他应用（0/6 项），可在 Ctrl+, 中重新打开系统设置".to_string(),
        n => format!(
            "默认看图器：{n}/6 项常用格式已设为琉璃看图，可在 Ctrl+, 中重新打开系统设置完成其余格式"
        ),
    }
}

fn open_external_uri(hwnd: HWND, uri: &str) -> bool {
    let h_uri = HSTRING::from(uri);
    let result = unsafe {
        ShellExecuteW(
            hwnd,
            w!("open"),
            PCWSTR(h_uri.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOW,
        )
    };
    result.0 as isize > 32
}

/// P3-4 fix: whether a canvas / titlebar press may start the native caption drag
/// (`WM_NCLBUTTONDOWN(HTCAPTION)`). A borderless fullscreen window is a `WS_POPUP` covering
/// the whole monitor, so the system would drag it off-screen and expose the desktop —
/// fullscreen never starts a native window drag.
fn can_begin_native_window_drag(fullscreen: bool) -> bool {
    !fullscreen
}

fn begin_native_window_drag(hwnd: HWND) {
    unsafe {
        let _ = ReleaseCapture();
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let lp = (((pt.y as u16) as usize) << 16) | ((pt.x as u16) as usize);
        SendMessageW(
            hwnd,
            WM_NCLBUTTONDOWN,
            WPARAM(HTCAPTION as usize),
            LPARAM(lp as isize),
        );
    }
}

fn loword(l: usize) -> i32 {
    (l & 0xFFFF) as i16 as i32
}

fn hiword(l: usize) -> i32 {
    ((l >> 16) & 0xFFFF) as i16 as i32
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let _cs = &*(lparam.0 as *const CREATESTRUCTW);
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    if msg == WM_NCCALCSIZE && wparam.0 != 0 {
        // Frameless window: the whole window rect becomes the client area. When maximized, the
        // window rect overhangs the monitor by the invisible resize border, so inset the client
        // rect by that thickness (classic custom-titlebar fix) to keep content on-screen.
        if IsZoomed(hwnd).as_bool() {
            let params = lparam.0 as *mut NCCALCSIZE_PARAMS;
            if !params.is_null() {
                let dpi = GetDpiForWindow(hwnd).max(96);
                let border_x = GetSystemMetricsForDpi(SM_CXFRAME, dpi)
                    + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                let border_y = GetSystemMetricsForDpi(SM_CYFRAME, dpi)
                    + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                let rc = &mut (*params).rgrc[0];
                rc.left += border_x;
                rc.right -= border_x;
                rc.top += border_y;
                rc.bottom -= border_y;
            }
        }
        return LRESULT(0);
    }

    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppState;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let state = &mut *ptr;

    match msg {
        WM_APP_DECODE_DONE => {
            while let Ok(res) = state.decode_rx.try_recv() {
                state.apply_decoded(res);
            }
            LRESULT(0)
        }
        WM_APP_FOLDER_SCANNED => {
            while let Ok(scan) = state.folder_rx.try_recv() {
                // Only the newest scan may replace the folder list. A slow scan for a
                // previously opened folder can finish after the user has already moved on.
                if scan.seq != state.folder_scan_seq {
                    continue;
                }
                // A scan that finishes after the user pasted a clipboard image must not
                // resurrect the previous folder's prev/next navigation.
                if state.current_path.is_none() {
                    continue;
                }
                // Defensive path check: even a matching sequence must belong to the
                // directory of the picture currently on screen.
                if state.current_path.as_ref().map(|p| p.parent()) != Some(scan.path.parent()) {
                    continue;
                }
                // P3-2: the sorted list replaces the folder; cached pre-decodes and
                // in-flight thumbnails from the previous order are dropped together.
                state.adopt_folder_scan(scan.nav);
                // P3-2: the scan cleared the cache (the order may have changed) — put the
                // picture on screen back in, so stepping away and back still hits, then
                // warm the new neighbours.
                if let (Some(path), Some(asset)) =
                    (state.current_path.clone(), state.current_asset.clone())
                {
                    state.insert_cache(path, asset);
                }
                state.push_ui_state(None);
                state.trigger_adjacent_preload();
            }
            LRESULT(0)
        }
        WM_APP_PRELOAD_DONE => {
            while let Ok(msg) = state.preload_rx.try_recv() {
                // P3-2: only a job that is still pending under the current cache epoch may
                // be inserted — results that arrive after an invalidate (save / delete) or
                // a clear (folder / sort change) are stale and dropped.
                if state.preload.finish_pending(&msg.path) && msg.epoch == state.preload.epoch() {
                    if let Some(asset) = msg.asset {
                        state.insert_cache(msg.path, asset);
                    }
                }
            }
            LRESULT(0)
        }
        WM_APP_SVG_RERASTER_DONE => {
            while let Ok(msg) = state.svg_rx.try_recv() {
                if state.load_seq.is_current(msg.gen_id) {
                    if let Some(asset) = &mut state.current_asset {
                        let scale_ratio = msg.scale / asset.svg_raster_scale.max(0.01);
                        asset.width = msg.frame.width;
                        asset.height = msg.frame.height;
                        asset.svg_raster_scale = msg.scale;
                        asset.frames = vec![msg.frame];
                        if !state.view.fit_mode {
                            state.view.zoom /= scale_ratio;
                        }
                        let frame_copy = asset.primary_frame().clone();
                        if state.upload_frame_recovering(&frame_copy).is_ok() {
                            state.render_now();
                        }
                    }
                }
            }
            LRESULT(0)
        }
        WM_APP_THUMBS_DONE => {
            state.drain_thumb_results();
            LRESULT(0)
        }
        WM_APP_COMPARE_DONE => {
            // P3-3: picture B of the compare finished decoding (stale sequences dropped).
            while let Ok(msg) = state.compare_rx.try_recv() {
                state.apply_compare_result(msg);
            }
            LRESULT(0)
        }
        WM_APP_STITCH_DONE => {
            while let Ok(msg) = state.stitch_rx.try_recv() {
                state.apply_stitch_result(msg);
            }
            LRESULT(0)
        }
        WM_APP_STITCH_ADDED => {
            while let Ok(msg) = state.stitch_add_rx.try_recv() {
                state.apply_stitch_added(msg);
            }
            LRESULT(0)
        }
        WM_APP_PASTE_STITCH_DONE => {
            while let Ok(msg) = state.paste_stitch_rx.try_recv() {
                state.apply_paste_stitch_result(msg);
            }
            LRESULT(0)
        }
        WM_APP_EXTERNAL_OPEN => {
            while let Ok(opt_path) = state.external_rx.try_recv() {
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
                let _ = SetForegroundWindow(hwnd);
                if let Some(p) = opt_path {
                    if p.is_file() {
                        state.guard_dirty_or_run(PendingNav::OpenPath {
                            path: p,
                            scan_folder: true,
                            folder_index: None,
                        });
                    }
                }
            }
            LRESULT(0)
        }
        WM_APP_MOUNT_WEBVIEW => {
            mount_webview_overlay(state);
            LRESULT(0)
        }
        WM_APP_UPDATE_EVENT => {
            while let Ok(ev) = state.update_rx.try_recv() {
                state.process_update_event(ev);
            }
            LRESULT(0)
        }
        WM_APP_GRACEFUL_SHUTDOWN => {
            // A sibling's overwrite update signalled shutdown. Unsaved edits must never be
            // force-closed; if the document is dirty, keep the window alive and let the
            // installer's sibling wait abort the update.
            if !state.doc.dirty {
                state.guard_dirty_or_run(PendingNav::Close);
            }
            LRESULT(0)
        }
        updater::apply::WM_APP_UPDATE_PROBE => {
            let pending_prompt = state.pending_nav.is_some()
                || state.pending_recycle.is_some()
                || state.pending_static_save.is_some()
                || state.native_modal_open;
            let safe = if updater::apply::update_probe_safe(state.doc.dirty, pending_prompt) {
                state.pending_recycle = None;
                state.pending_static_save = None;
                state.pending_nav = None;
                1
            } else {
                0
            };
            LRESULT(safe)
        }
        WM_APP_DRAG_OVER => {
            let active = wparam.0 != 0;
            let script = format!(
                "if(window.__glassview_set_drag_over)window.__glassview_set_drag_over({active});"
            );
            state.webview.borrow_mut().exec_script(&script);
            LRESULT(0)
        }
        WM_APP_DROP_PATHS => {
            let raw = lparam.0 as *mut Vec<PathBuf>;
            if !raw.is_null() {
                let paths = *Box::from_raw(raw);
                state.handle_dropped_paths(paths);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == ANIM_TIMER_ID {
                state.advance_anim_frame();
            } else if wparam.0 == SVG_DEBOUNCE_TIMER_ID {
                let _ = KillTimer(hwnd, SVG_DEBOUNCE_TIMER_ID);
                state.maybe_spawn_svg_reraster();
            } else if wparam.0 == UPDATE_DELAY_TIMER_ID {
                let _ = KillTimer(hwnd, UPDATE_DELAY_TIMER_ID);
                state.trigger_check_update(true);
            } else if wparam.0 == LOAD_HINT_TIMER_ID {
                // P3-1: the 120 ms loading-hint delay elapsed — show the pill only if the
                // decode is still running (a finished one already killed this timer).
                state.on_load_hint_timer();
            } else if wparam.0 == RENDER_RETRY_TIMER_ID {
                // P1-2: the rebuild after a device loss failed (graphics stack still
                // restarting) — try again; the timer is killed once a frame renders cleanly.
                if state.renderer.is_none() {
                    state.rebuild_renderer(DeviceLossKind::Removed);
                }
                if state.renderer.is_some() {
                    state.render_now();
                }
            } else if wparam.0 == SLIDESHOW_TIMER_ID {
                // P3-2: auto-advance one picture when the stage is clear, else auto-pause.
                state.on_slideshow_tick();
            } else if wparam.0 == DEFAULT_APPS_RECHECK_TIMER_ID {
                state.on_default_apps_focus_check();
            } else if wparam.0 == PASTE_ANIM_TIMER_ID {
                state.on_paste_anim_tick();
            }
            LRESULT(0)
        }
        WM_SIZE => {
            let w = (lparam.0 & 0xFFFF) as u32;
            let h = ((lparam.0 >> 16) & 0xFFFF) as u32;
            if w > 0 && h > 0 {
                if let Some(renderer) = state.renderer.as_mut() {
                    let _ = renderer.resize(w, h);
                }
                state.webview.borrow().resize(w as i32, h as i32);
                if let (Some(base), Some(ov)) =
                    (state.current_asset.as_ref(), state.paste_overlay.as_ref())
                {
                    let bw = base.width as f32;
                    let bh = base.height as f32;
                    let ow = ov.asset.width as f32;
                    let oh = ov.asset.height as f32;
                    let edge = ov.commit.as_ref().map(|c| c.edge).or(ov.hovered_edge);
                    let commit_fit = ov.commit.is_some();
                    let cam = state.paste_overlay_target_camera(bw, bh, ow, oh, edge, commit_fit);
                    if let Some(ov) = state.paste_overlay.as_mut() {
                        ov.target_camera = cam;
                        if let Some(c) = ov.commit.as_mut() {
                            c.target_camera = cam;
                        }
                    }
                }
                state.render_now();
            }
            // Push maximize/restore state so the WebView can swap the maximize/restore glyph,
            // and keep the DWM corner preference in sync (rounded restored / square maximized).
            let size_kind = wparam.0 as u32;
            if size_kind == SIZE_MAXIMIZED || size_kind == SIZE_RESTORED {
                // P3-2: fullscreen keeps square corners even though the window is not maximized.
                apply_window_corner_preference(hwnd, state.fullscreen.is_some());
                state.push_ui_state(None);
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let new_dpi = (wparam.0 & 0xFFFF) as f32;
            state.webview.borrow_mut().set_dpi_scale(new_dpi / 96.0);
            // M1b-4: the glass blur sigma and the reported CSS-px rects both scale with DPI.
            // Re-scale the widgets cached so far instead of waiting for the next UI report.
            if let Some(renderer) = state.renderer.as_mut() {
                let _ = renderer.set_glass_dpi_scale(new_dpi / 96.0);
            }
            state.glass_rects_phys.clear();
            state.apply_glass_regions();
            let suggested = &*(lparam.0 as *const RECT);
            let _ = SetWindowPos(
                hwnd,
                None,
                suggested.left,
                suggested.top,
                suggested.right - suggested.left,
                suggested.bottom - suggested.top,
                SWP_NOZORDER,
            );
            LRESULT(0)
        }
        WM_SETTINGCHANGE => {
            if state.config.theme_mode == ThemeMode::System {
                state.apply_visual_settings();
                state.push_ui_state(None);
            }
            LRESULT(0)
        }
        WM_DROPFILES => {
            let hdrop = HDROP(wparam.0 as *mut _);
            // P1-1: buffer sized from DragQueryFileW's own length query — the old fixed
            // [u16; 1024] stack buffer truncated dropped paths past 1023 characters.
            let paths = clipboard::hdrop_paths(hdrop);
            DragFinish(hdrop);
            state.handle_dropped_paths(paths);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = loword(lparam.0 as usize);
            let y = hiword(lparam.0 as usize);

            if !matches!(state.canvas_drag, CanvasDrag::None) {
                state.handle_canvas_mousemove(x, y);
                return LRESULT(0);
            }

            // P3-1: while the colour eyedropper is armed every move over the canvas
            // re-samples the pixel under the cursor and drives the floating HUD.
            if state.eyedropper {
                state.update_eyedropper_at(x, y);
            }

            let keys = if (wparam.0 & 1) != 0 {
                COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_LEFT_BUTTON
            } else {
                COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_NONE
            };
            state.webview.borrow().send_mouse_input(
                COREWEBVIEW2_MOUSE_EVENT_KIND_MOVE,
                keys,
                0,
                x,
                y,
            );
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = loword(lparam.0 as usize);
            let y = hiword(lparam.0 as usize);
            // P2-1: any left click dismisses the canvas context menu (the WebView closes its
            // own copy on pointerdown / via `__glassview_dismiss_popovers`).
            state.context_menu_open = false;
            if state.webview.borrow().is_point_in_ui(x, y) {
                state.ui_mouse_captured = true;
                SetCapture(hwnd);
                state.webview.borrow().send_mouse_input(
                    COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_DOWN,
                    COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_LEFT_BUTTON,
                    0,
                    x,
                    y,
                );
            } else if state.eyedropper {
                // P3-1: with the eyedropper armed a canvas left click only picks the colour
                // (copies #RRGGBB, toasts and disarms) — it never starts a pan drag.
                let _ = SetFocus(hwnd);
                state.eyedropper_click(x, y);
            } else {
                // P2-1: a canvas click hands keyboard focus back to the native window, so the
                // single-key shortcuts (E / R / arrows / ...) keep working after a dock button
                // or filmstrip tile click moved focus into the WebView.
                let _ = SetFocus(hwnd);
                state.webview.borrow_mut().exec_script(
                    "if(window.__glassview_dismiss_popovers)window.__glassview_dismiss_popovers();",
                );
                state.handle_canvas_mousedown(x, y);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = loword(lparam.0 as usize);
            let y = hiword(lparam.0 as usize);
            if !matches!(state.canvas_drag, CanvasDrag::None) {
                state.handle_canvas_mouseup();
            } else if state.ui_mouse_captured {
                state.ui_mouse_captured = false;
                let _ = ReleaseCapture();
                state.webview.borrow().send_mouse_input(
                    COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_UP,
                    COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_NONE,
                    0,
                    x,
                    y,
                );
            } else {
                state.webview.borrow().send_mouse_input(
                    COREWEBVIEW2_MOUSE_EVENT_KIND_LEFT_BUTTON_UP,
                    COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_NONE,
                    0,
                    x,
                    y,
                );
            }
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            let x = loword(lparam.0 as usize);
            let y = hiword(lparam.0 as usize);
            if !state.webview.borrow().is_point_in_ui(x, y) && state.paste_overlay.is_none() {
                if state.mode == EditorMode::Annotate {
                    let Some(pt) = state.renderer.as_ref().map(|renderer| {
                        renderer.screen_to_image(
                            x as f32,
                            y as f32,
                            &state.view,
                            &state.doc,
                            state.mode,
                        )
                    }) else {
                        return LRESULT(0);
                    };
                    let tol = (14.0 / state.view.zoom.max(0.1)).clamp(4.0, 48.0);
                    if let Some(hit_id) = state.doc.hit_test_item(pt, tol) {
                        if let Some(item) = state.doc.items.iter().find(|i| i.id == hit_id).cloned()
                        {
                            if let AnnotationKind::Text {
                                pos,
                                content,
                                color_rgb,
                                font_size,
                                bg_rgb,
                            } = item.kind
                            {
                                state.open_ime_at(
                                    pos,
                                    Some((hit_id, content, color_rgb, font_size, bg_rgb)),
                                );
                                return LRESULT(0);
                            }
                        }
                    }
                } else if state.mode == EditorMode::View {
                    let dpi = state.webview.borrow().dpi_scale();
                    if (y as f32 / dpi) <= 56.0 || state.current_asset.is_none() {
                        state.handle_ui_action(UiAction::ToggleMaximize);
                    } else {
                        state.toggle_fit_actual();
                    }
                }
            }
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            let x = loword(lparam.0 as usize);
            let y = hiword(lparam.0 as usize);
            if state.webview.borrow().is_point_in_ui(x, y) {
                state.webview.borrow().send_mouse_input(
                    COREWEBVIEW2_MOUSE_EVENT_KIND_RIGHT_BUTTON_DOWN,
                    COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS(2),
                    0,
                    x,
                    y,
                );
            } else if state.paste_overlay.is_some() {
                let _ = SetFocus(hwnd);
                state.cancel_paste_overlay(true);
            } else if state.eyedropper {
                // P3-1: a canvas right click leaves the eyedropper first — it never opens
                // the context menu (or anything else) from under the picker.
                let _ = SetFocus(hwnd);
                state.exit_eyedropper(Some("已退出取色吸管"));
            } else if state.mode == EditorMode::View
                && state.current_asset.is_some()
                && !state.ime_active
                && state.pending_nav.is_none()
                && state.pending_recycle.is_none()
                && state.pending_static_save.is_none()
            {
                // P2-1: canvas context menu. Physical pixels -> CSS px for the WebView.
                let _ = SetFocus(hwnd);
                let dpi = state.webview.borrow().dpi_scale();
                let cx = (x as f32 / dpi).round() as i32;
                let cy = (y as f32 / dpi).round() as i32;
                state.context_menu_tile = state.hit_test_stitched_tile(x, y);
                let has_restitch = state.context_menu_tile.is_some();
                state.context_menu_open = true;
                state.webview.borrow_mut().exec_script(&format!(
                    "if(window.__glassview_context_menu)window.__glassview_context_menu({cx},{cy},{has_restitch});"
                ));
            } else if state.mode == EditorMode::Annotate
                && !state.ime_active
                && state.pending_nav.is_none()
                && state.pending_recycle.is_none()
                && state.pending_static_save.is_none()
            {
                if let Some(tile_idx) = state.hit_test_stitched_tile(x, y) {
                    let _ = SetFocus(hwnd);
                    state.detach_stitched_tile(tile_idx, None);
                }
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let x = loword(lparam.0 as usize);
            let y = hiword(lparam.0 as usize);
            if state.webview.borrow().is_point_in_ui(x, y) {
                state.webview.borrow().send_mouse_input(
                    COREWEBVIEW2_MOUSE_EVENT_KIND_RIGHT_BUTTON_UP,
                    COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_NONE,
                    0,
                    x,
                    y,
                );
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as i16) as i32;
            let mut pt = POINT {
                x: loword(lparam.0 as usize),
                y: hiword(lparam.0 as usize),
            };
            let _ = windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut pt);

            // P2-1: scrolling dismisses the canvas context menu.
            if state.context_menu_open {
                state.context_menu_open = false;
                state.webview.borrow_mut().exec_script(
                    "if(window.__glassview_close_context_menu)window.__glassview_close_context_menu();",
                );
            }
            if state.webview.borrow().is_point_in_ui(pt.x, pt.y) {
                state.webview.borrow().send_mouse_input(
                    COREWEBVIEW2_MOUSE_EVENT_KIND_WHEEL,
                    COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS_NONE,
                    delta as u32,
                    pt.x,
                    pt.y,
                );
            } else {
                let factor = if delta > 0 { 1.15 } else { 1.0 / 1.15 };
                state.zoom_by(factor, Some((pt.x as f32, pt.y as f32)));
                if let Some(ov) = state.paste_overlay.as_mut() {
                    if ov.commit.is_none() {
                        ov.target_camera = (state.view.zoom, state.view.pan_x, state.view.pan_y);
                    }
                }
                state.refresh_cursor_at_pointer();
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if state.ime_active {
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            let vk = wparam.0 as u16;
            let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
            let shift = (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;

            // P2-1: the glass "移入回收站" dialog is modal — Esc cancels it and every other
            // key is swallowed so no shortcut can act on the file awaiting confirmation.
            if state.pending_recycle.is_some() {
                if vk == VK_ESCAPE.0 {
                    state.handle_ui_action(UiAction::CancelRecycle);
                }
                return LRESULT(0);
            }
            // P2-3: the static-rasterization risk dialog is modal too — Esc cancels it and
            // every other key is swallowed so no shortcut can save behind the question.
            if state.pending_static_save.is_some() {
                if vk == VK_ESCAPE.0 {
                    state.handle_ui_action(UiAction::StaticSaveChoice("cancel".to_string()));
                }
                return LRESULT(0);
            }
            if vk == VK_ESCAPE.0 {
                if state.paste_overlay.is_some() {
                    state.cancel_paste_overlay(true);
                    return LRESULT(0);
                }
                if state.stitch.is_some() {
                    state.close_stitch();
                    return LRESULT(0);
                }
                // P2-1 + P2-5 + P3-1 + P3-2: Esc is layered. The View-mode colour eyedropper
                // is disarmed first, then an open canvas context menu is closed, then any
                // other dismissible popover (EXIF info, settings, update card, custom color
                // picker) — the UI closes its top-most surface through
                // `__glassview_escape_popover`. A running slideshow stops next, then
                // borderless fullscreen is left; only when nothing is open does Esc fall
                // through to the mode shortcut (View mode closes the window).
                match escape_target(
                    state.context_menu_open,
                    state.popover_open,
                    state.eyedropper,
                    state.compare_active(),
                    state.slideshow.active,
                    state.fullscreen.is_some(),
                ) {
                    EscapeTarget::ExitEyedropper => {
                        state.exit_eyedropper(Some("已退出取色吸管"));
                        return LRESULT(0);
                    }
                    EscapeTarget::CloseContextMenu => {
                        state.context_menu_open = false;
                        state.webview.borrow_mut().exec_script(
                            "if(window.__glassview_close_context_menu)window.__glassview_close_context_menu();",
                        );
                        return LRESULT(0);
                    }
                    EscapeTarget::DismissPopover => {
                        state.webview.borrow_mut().exec_script(
                            "if(window.__glassview_escape_popover)window.__glassview_escape_popover();",
                        );
                        return LRESULT(0);
                    }
                    EscapeTarget::ExitCompare => {
                        state.exit_compare(true);
                        return LRESULT(0);
                    }
                    EscapeTarget::StopSlideshow => {
                        state.stop_slideshow(true);
                        return LRESULT(0);
                    }
                    EscapeTarget::ExitFullscreen => {
                        state.exit_fullscreen(true);
                        return LRESULT(0);
                    }
                    EscapeTarget::ModeShortcut => {}
                }
                match state.mode {
                    EditorMode::Crop => state.handle_ui_action(UiAction::CancelCrop),
                    EditorMode::Annotate => {
                        state.handle_ui_action(UiAction::SetMode(EditorMode::View))
                    }
                    EditorMode::View => state.handle_ui_action(UiAction::Close),
                }
            } else if state.stitch.is_some() {
                // The stitch dialog is modal: shortcuts act only on its own controls,
                // never on the image behind it.
                if ctrl && vk == b'V' as u16 {
                    state.paste_stitch_from_clipboard();
                } else if ctrl && vk == b'S' as u16 {
                    state.stitch_confirm();
                }
                return LRESULT(0);
            } else if vk == VK_F11.0 {
                // P3-2: F11 toggles borderless fullscreen (works in every mode).
                state.handle_ui_action(UiAction::ToggleFullscreen);
            } else if vk == VK_F5.0 {
                // P3-2: F5 starts / stops the slideshow (View mode).
                if state.mode == EditorMode::View {
                    state.handle_ui_action(UiAction::ToggleSlideshow);
                }
            } else if ctrl && vk == b'Z' as u16 {
                state.handle_ui_action(UiAction::Undo);
            } else if ctrl && vk == b'Y' as u16 {
                state.handle_ui_action(UiAction::Redo);
            } else if ctrl && shift && vk == b'S' as u16 {
                state.handle_ui_action(UiAction::SaveAs);
            } else if ctrl && vk == b'S' as u16 {
                state.handle_ui_action(UiAction::Save);
            } else if ctrl && vk == b'C' as u16 {
                state.handle_ui_action(UiAction::CopyImage);
            } else if ctrl && vk == b'V' as u16 {
                state.paste_from_clipboard();
            } else if ctrl && vk == b'P' as u16 {
                // P3-3: Ctrl+P prints the current composite through the native print dialog.
                state.handle_ui_action(UiAction::Print);
            } else if ctrl && vk == b'O' as u16 {
                state.handle_ui_action(UiAction::OpenFile);
            } else if ctrl && vk == VK_OEM_COMMA.0 {
                state.webview.borrow_mut().exec_script(
                    "if(window.__glassview_toggle_settings)window.__glassview_toggle_settings();",
                );
            } else if vk == VK_DELETE.0 || vk == VK_BACK.0 {
                if state.mode == EditorMode::Annotate {
                    state.handle_ui_action(UiAction::DeleteSelected);
                } else if vk == VK_DELETE.0 {
                    // P2-1: View mode Del moves the file to the Recycle Bin. Backspace keeps
                    // its old no-op so a stray Backspace can never recycle anything.
                    state.handle_ui_action(UiAction::RecycleCurrent);
                }
            } else if vk == VK_LEFT.0 && state.mode == EditorMode::View {
                state.handle_ui_action(UiAction::Prev);
            } else if vk == VK_RIGHT.0 && state.mode == EditorMode::View {
                state.handle_ui_action(UiAction::Next);
            } else if vk == VK_SPACE.0 && state.mode == EditorMode::View {
                // P3-2: while a slideshow is active Space pauses / resumes it; otherwise
                // it keeps toggling animated GIF / WebP playback as before.
                if state.slideshow.active {
                    state.handle_ui_action(UiAction::ToggleSlideshowPause);
                } else {
                    state.handle_ui_action(UiAction::ToggleAnim);
                }
            } else if vk == VK_OEM_PLUS.0 {
                state.handle_ui_action(UiAction::ZoomIn);
            } else if vk == VK_OEM_MINUS.0 {
                state.handle_ui_action(UiAction::ZoomOut);
            } else if vk == b'0' as u16 {
                state.handle_ui_action(UiAction::ZoomFit);
            } else if !ctrl && vk == b'E' as u16 {
                let next = if state.mode == EditorMode::Annotate {
                    EditorMode::View
                } else {
                    EditorMode::Annotate
                };
                state.handle_ui_action(UiAction::SetMode(next));
            } else if !ctrl && vk == b'I' as u16 && state.mode == EditorMode::View {
                // P2-1: `I` toggles the right-side EXIF info overlay (View mode only).
                state.handle_ui_action(UiAction::RequestInfo);
            } else if !ctrl && vk == b'T' as u16 && state.mode == EditorMode::View {
                // P2-1: `T` toggles the bottom thumbnail filmstrip (Annotate mode keeps `T`
                // for the text tool below).
                state.handle_ui_action(UiAction::ToggleFilmstrip);
            } else if !ctrl && vk == b'K' as u16 && state.mode == EditorMode::View {
                // P3-1: `K` arms / disarms the canvas colour eyedropper (View mode only).
                state.handle_ui_action(UiAction::ToggleEyedropper);
            } else if !ctrl && vk == b'V' as u16 && state.mode == EditorMode::View {
                // P3-3: `V` toggles the dual-image compare with the next picture (split-wipe).
                state.handle_ui_action(UiAction::ToggleCompare);
            } else if !ctrl && vk == b'X' as u16 && state.mode == EditorMode::View {
                // P3-3: `X` swaps picture A and picture B while comparing.
                state.handle_ui_action(UiAction::SwapCompare);
            } else if !ctrl && vk == b'G' as u16 && state.mode == EditorMode::View {
                // P3-1: `G` toggles the high-zoom pixel grid (visible at ≥800%).
                let on = !state.config.pixel_grid;
                state.handle_ui_action(UiAction::SetPixelGrid(on));
            } else if !ctrl && vk == b'C' as u16 {
                state.handle_ui_action(UiAction::SetMode(EditorMode::Crop));
            } else if !ctrl && state.mode == EditorMode::Annotate {
                match vk as u8 {
                    b'V' => state.handle_ui_action(UiAction::SetTool(ToolKind::Select)),
                    b'R' => state.handle_ui_action(UiAction::SetTool(ToolKind::RectBox)),
                    b'A' => state.handle_ui_action(UiAction::SetTool(ToolKind::Arrow)),
                    b'M' => state.handle_ui_action(UiAction::SetTool(ToolKind::Mosaic)),
                    b'P' => state.handle_ui_action(UiAction::SetTool(ToolKind::Stroke)),
                    b'T' => state.handle_ui_action(UiAction::SetTool(ToolKind::Text)),
                    b'B' => state.handle_ui_action(UiAction::SetTool(ToolKind::Callout)),
                    _ => {}
                }
            } else if !ctrl && vk == b'R' as u16 {
                state.handle_ui_action(UiAction::RotateCw);
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            // Non-client window edges (HTLEFT / HTTOPLEFT / ...) must keep Windows' native
            // resize cursors instead of being overridden by client-area canvas cursors.
            let hit_code = (lparam.0 & 0xFFFF) as u32;
            if hit_code != HTCLIENT {
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            let mut pt = POINT::default();
            if GetCursorPos(&mut pt).is_ok() {
                let _ = windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut pt);
                if matches!(state.canvas_drag, CanvasDrag::None)
                    && state.webview.borrow().is_point_in_ui(pt.x, pt.y)
                {
                    if let Some(hcur) = state.webview.borrow().cursor() {
                        SetCursor(hcur);
                        return LRESULT(1);
                    }
                    return DefWindowProcW(hwnd, msg, wparam, lparam);
                }
                state.apply_canvas_cursor(pt.x, pt.y);
                return LRESULT(1);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_NCHITTEST => {
            // A maximized window's rect overhangs the monitor by the invisible resize border;
            // exposing resize edges there would show resize cursors and let the user drag a
            // maximized window loose. Treat the whole maximized window as client area.
            // P3-2: a fullscreen window never exposes resize edges either.
            if state.fullscreen.is_some() || IsZoomed(hwnd).as_bool() {
                return LRESULT(HTCLIENT as isize);
            }
            let mut rc = RECT::default();
            let _ = GetWindowRect(hwnd, &mut rc);
            let x = loword(lparam.0 as usize);
            let y = hiword(lparam.0 as usize);
            let border = 6;
            let left = x < rc.left + border;
            let right = x >= rc.right - border;
            let top = y < rc.top + border;
            let bottom = y >= rc.bottom - border;
            if top && left {
                return LRESULT(HTTOPLEFT as isize);
            }
            if top && right {
                return LRESULT(HTTOPRIGHT as isize);
            }
            if bottom && left {
                return LRESULT(HTBOTTOMLEFT as isize);
            }
            if bottom && right {
                return LRESULT(HTBOTTOMRIGHT as isize);
            }
            if left {
                return LRESULT(HTLEFT as isize);
            }
            if right {
                return LRESULT(HTRIGHT as isize);
            }
            if top {
                return LRESULT(HTTOP as isize);
            }
            if bottom {
                return LRESULT(HTBOTTOM as isize);
            }
            LRESULT(HTCLIENT as isize)
        }
        WM_CLOSE => {
            state.guard_dirty_or_run(PendingNav::Close);
            LRESULT(0)
        }
        WM_DESTROY => {
            state.update_cancel.store(true, AtomicOrdering::Relaxed);
            state.stop_anim_timer();
            unsafe {
                let _ = KillTimer(hwnd, UPDATE_DELAY_TIMER_ID);
                let _ = KillTimer(hwnd, DEFAULT_APPS_RECHECK_TIMER_ID);
            }
            if state.drop_target.take().is_some() {
                unsafe {
                    let _ = RevokeDragDrop(hwnd);
                }
            }
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn file_size_of_reads_metadata_and_handles_missing_paths() {
        assert_eq!(file_size_of(None), 0);
        let missing = std::env::temp_dir()
            .join("glassview-missing-dir-for-test")
            .join("nope.bin");
        assert_eq!(file_size_of(Some(&missing)), 0);

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "glassview-filesize-{}-{}.bin",
            std::process::id(),
            stamp
        ));
        std::fs::write(&path, [0u8; 37]).expect("write temp fixture");
        assert_eq!(file_size_of(Some(&path)), 37);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn fit_window_rect_scales_with_monitor_dpi_and_work_area() {
        let work = (0, 0, 1920, 1040);
        // 96 DPI: an 800×600 image opens 1:1 and centred in the work area.
        assert_eq!(fit_window_rect(800, 600, work, 96), (560, 220, 800, 600));
        // A DPI below 96 is treated as 96 (never shrinks below 1:1 logical).
        assert_eq!(fit_window_rect(800, 600, work, 0), (560, 220, 800, 600));
        // 150% DPI: the same image maps to 1200×900 physical, clamped to 84% of work height.
        assert_eq!(fit_window_rect(800, 600, work, 144), (378, 83, 1164, 873));
        // 200% DPI on a large work area: full 2× physical copy (800×600 → 1600×1200 physical).
        assert_eq!(
            fit_window_rect(800, 600, (0, 0, 2560, 1600), 192),
            (480, 200, 1600, 1200)
        );
        // A 400×300 image at 200% would be 800×600 physical, below the 640×440 logical
        // minimum (1280×880 physical) — the minimum wins, exactly like at 96 DPI.
        assert_eq!(
            fit_window_rect(400, 300, (0, 0, 2560, 1400), 192),
            (640, 260, 1280, 880)
        );
        // Tiny images keep the 640×440 logical minimum, scaled with the monitor DPI.
        assert_eq!(fit_window_rect(100, 100, work, 96), (640, 300, 640, 440));
        assert_eq!(
            fit_window_rect(100, 100, (0, 0, 2560, 1400), 192),
            (640, 260, 1280, 880)
        );
        // A work area smaller than the minimum wins: 84% of the work area, never overflowing.
        assert_eq!(
            fit_window_rect(100, 100, (0, 0, 500, 400), 96),
            (40, 32, 420, 336)
        );
        // Oversized images are clamped to 84% of the work area with the aspect ratio kept.
        assert_eq!(fit_window_rect(8000, 6000, work, 96), (378, 83, 1164, 873));
        // Secondary monitor to the right of the primary: centred inside its own work area.
        assert_eq!(
            fit_window_rect(800, 600, (1920, 0, 3840, 1040), 96),
            (2480, 220, 800, 600)
        );
        // Sweep: every result stays fully inside the work area and keeps a positive size.
        for dpi in [96u32, 120, 144, 192, 240] {
            for (w, h) in [
                (1u32, 1u32),
                (640, 480),
                (1920, 1080),
                (3840, 2160),
                (12000, 400),
            ] {
                let (x, y, ww, wh) = fit_window_rect(w, h, (100, 50, 2020, 1090), dpi);
                assert!(
                    x >= 100 && y >= 50 && x + ww <= 2020 && y + wh <= 1090,
                    "dpi {dpi} {w}x{h} -> {x},{y} {ww}x{wh}"
                );
                assert!(ww > 0 && wh > 0);
            }
        }
    }

    #[test]
    fn saved_file_format_label_matches_extension() {
        assert_eq!(format_label_for_path(Path::new("a/b/c.png")), "PNG");
        assert_eq!(format_label_for_path(Path::new("a/photo.JPG")), "JPEG");
        assert_eq!(format_label_for_path(Path::new("x.jpeg")), "JPEG");
        assert_eq!(format_label_for_path(Path::new("x.bmp")), "BMP");
        assert_eq!(format_label_for_path(Path::new("x.TIFF")), "TIFF");
        // P2-3: WebP exports adopt the decoder's own "WebP" label.
        assert_eq!(format_label_for_path(Path::new("x.webp")), "WebP");
        assert_eq!(format_label_for_path(Path::new("x.WEBP")), "WebP");
        assert_eq!(format_label_for_path(Path::new("noext")), "PNG");
    }

    // -------------------------------------------------------------------------------------
    // P1-2: window backdrop material cascade (Win11 DWM acrylic → Win10 legacy → solid)
    // -------------------------------------------------------------------------------------

    #[test]
    fn backdrop_candidates_follow_os_build_and_override() {
        use BackdropStrategy::*;
        // Windows 10 (19045) and anything before 22621: no DWMWA_SYSTEMBACKDROP_TYPE —
        // legacy acrylic first, semi-transparent solid behind it.
        assert!(!supports_dwm_system_backdrop(19045));
        assert!(!supports_dwm_system_backdrop(22620));
        assert_eq!(
            backdrop_candidates(19045, None),
            vec![LegacyAcrylic, SemiTransparentSolid]
        );
        assert_eq!(
            backdrop_candidates(0, None),
            vec![LegacyAcrylic, SemiTransparentSolid]
        );
        // Windows 11 22H2 (22621) and newer: DWM system acrylic first, legacy + solid behind.
        assert!(supports_dwm_system_backdrop(22621));
        assert!(supports_dwm_system_backdrop(28000));
        assert_eq!(
            backdrop_candidates(22621, None),
            vec![DwmSystemBackdrop, LegacyAcrylic, SemiTransparentSolid]
        );
        // GLASSVIEW_FORCE_BACKDROP overrides for exercising every branch on one machine.
        assert_eq!(
            backdrop_candidates(28000, Some(BackdropOverride::LegacyAcrylic)),
            vec![LegacyAcrylic, SemiTransparentSolid]
        );
        assert_eq!(
            backdrop_candidates(28000, Some(BackdropOverride::Solid)),
            vec![SemiTransparentSolid]
        );
        assert_eq!(
            backdrop_candidates(19045, Some(BackdropOverride::Dwm)),
            vec![DwmSystemBackdrop, LegacyAcrylic, SemiTransparentSolid]
        );
        // Parsing.
        assert_eq!(
            parse_backdrop_override(Some("dwm")),
            Some(BackdropOverride::Dwm)
        );
        assert_eq!(
            parse_backdrop_override(Some(" Legacy ")),
            Some(BackdropOverride::LegacyAcrylic)
        );
        assert_eq!(
            parse_backdrop_override(Some("win10")),
            Some(BackdropOverride::LegacyAcrylic)
        );
        assert_eq!(
            parse_backdrop_override(Some("SOLID")),
            Some(BackdropOverride::Solid)
        );
        assert_eq!(parse_backdrop_override(Some("bogus")), None);
        assert_eq!(parse_backdrop_override(None), None);
    }

    #[test]
    fn backdrop_cascade_falls_through_to_solid_losslessly() {
        use BackdropStrategy::*;
        let win11 = backdrop_candidates(28000, None);
        let win10 = backdrop_candidates(19045, None);

        // Win11: DWM succeeds → DWM; the legacy accent is never called.
        let mut legacy_calls = 0;
        let s = pick_backdrop(
            &win11,
            || true,
            || {
                legacy_calls += 1;
                true
            },
        );
        assert_eq!(s, DwmSystemBackdrop);
        assert_eq!(legacy_calls, 0);

        // Win11: DWM fails → legacy acrylic is tried next and wins.
        assert_eq!(pick_backdrop(&win11, || false, || true), LegacyAcrylic);

        // Win10: DWM is never attempted; legacy acrylic wins when the accent call succeeds.
        let mut dwm_calls = 0;
        let s = pick_backdrop(
            &win10,
            || {
                dwm_calls += 1;
                true
            },
            || true,
        );
        assert_eq!(s, LegacyAcrylic);
        assert_eq!(dwm_calls, 0);

        // Win10 with the accent API failing → semi-transparent solid: no error, no panic.
        let s = pick_backdrop(&win10, || true, || false);
        assert_eq!(s, SemiTransparentSolid);
        assert_eq!(s.label(), "semi-transparent-solid");

        // Forced solid: neither backdrop API is even attempted.
        let solid = backdrop_candidates(28000, Some(BackdropOverride::Solid));
        let s = pick_backdrop(
            &solid,
            || panic!("DWM must not be tried when solid is forced"),
            || panic!("legacy accent must not be tried when solid is forced"),
        );
        assert_eq!(s, SemiTransparentSolid);

        // An empty candidate list still lands on the lossless fallback.
        assert_eq!(pick_backdrop(&[], || true, || true), SemiTransparentSolid);
    }

    #[test]
    fn acrylic_tint_is_theme_specific_abgr() {
        let dark = acrylic_tint(false);
        let light = acrylic_tint(true);
        assert_ne!(dark, light);
        // AABBGGRR: 80% alpha over the canvas substrate colours (#0E1118 dark, #EDF2FA light).
        assert_eq!(dark >> 24, 0xCC);
        assert_eq!(light >> 24, 0xCC);
        assert_eq!(dark & 0xFF, 0x0E); // R
        assert_eq!((dark >> 8) & 0xFF, 0x11); // G
        assert_eq!((dark >> 16) & 0xFF, 0x18); // B
        assert_eq!(light & 0xFF, 0xED); // R
        assert_eq!((light >> 8) & 0xFF, 0xF2); // G
        assert_eq!((light >> 16) & 0xFF, 0xFA); // B
    }

    #[test]
    fn recycle_guard_only_fires_for_a_real_file_in_view_mode() {
        // The happy path: a file on disk, View mode, nothing in the way.
        assert!(can_recycle_current(EditorMode::View, true, false, false));
        // Clipboard images have no path — Del is silently ignored.
        assert!(!can_recycle_current(EditorMode::View, false, false, false));
        // Annotate / Crop: Del deletes the selected annotation instead of the file.
        assert!(!can_recycle_current(
            EditorMode::Annotate,
            true,
            false,
            false
        ));
        assert!(!can_recycle_current(EditorMode::Crop, true, false, false));
        // The IME text box owns the keystroke.
        assert!(!can_recycle_current(EditorMode::View, true, true, false));
        // The unsaved-changes modal is asking a question: never delete behind it.
        assert!(!can_recycle_current(EditorMode::View, true, false, true));
    }

    /// P2-5 + P3-1 + P3-2 + P3-3: native Esc layering. A popover on screen (EXIF info via
    /// `I`, settings via `Ctrl+,`, update card, custom color picker) must consume Esc before
    /// it can ever be treated as the View-mode "close the window" shortcut; the context menu
    /// comes first, the dual-image compare (P3-3) right after the popovers, then slideshow /
    /// fullscreen; only when nothing is open does Esc reach the mode shortcut.
    #[test]
    fn esc_closes_popovers_before_the_window_shortcut() {
        use EscapeTarget::*;
        // escape_target(menu, popover, eyedropper, compare, slideshow, fullscreen)
        // Nothing open → the mode shortcut (View closes the window, as before).
        assert_eq!(
            escape_target(false, false, false, false, false, false),
            ModeShortcut
        );
        // EXIF info / settings / update card / color picker open → dismiss the popover only.
        assert_eq!(
            escape_target(false, true, false, false, false, false),
            DismissPopover
        );
        // Canvas context menu open → close the menu (it also reports popover_open, and the
        // context-menu branch still wins).
        assert_eq!(
            escape_target(true, true, false, false, false, false),
            CloseContextMenu
        );
        assert_eq!(
            escape_target(true, false, false, false, false, false),
            CloseContextMenu
        );
        // P3-1: the colour eyedropper is the first layer — Esc disarms it before the context
        // menu, any popover, the compare, the slideshow / fullscreen layers or the close shortcut.
        assert_eq!(
            escape_target(false, false, true, false, false, false),
            ExitEyedropper
        );
        assert_eq!(
            escape_target(false, true, true, false, false, false),
            ExitEyedropper
        );
        assert_eq!(
            escape_target(true, false, true, false, false, false),
            ExitEyedropper
        );
        assert_eq!(
            escape_target(true, true, true, true, true, true),
            ExitEyedropper
        );
        // P3-3: the dual-image compare is left before slideshow / fullscreen / the window
        // close shortcut, but after the context menu and any popover.
        assert_eq!(
            escape_target(false, false, false, true, false, false),
            ExitCompare
        );
        assert_eq!(
            escape_target(false, false, false, true, true, true),
            ExitCompare
        );
        assert_eq!(
            escape_target(false, true, false, true, false, false),
            DismissPopover
        );
        assert_eq!(
            escape_target(true, false, false, true, false, false),
            CloseContextMenu
        );
        // P3-2: a running slideshow stops before fullscreen is left and before the window
        // could ever close; a popover on top still closes first.
        assert_eq!(
            escape_target(false, false, false, false, true, false),
            StopSlideshow
        );
        assert_eq!(
            escape_target(false, false, false, false, true, true),
            StopSlideshow
        );
        assert_eq!(
            escape_target(false, true, false, false, true, false),
            DismissPopover
        );
        // P3-2: fullscreen alone → leave fullscreen, never close the window.
        assert_eq!(
            escape_target(false, false, false, false, false, true),
            ExitFullscreen
        );
        // Exhaustive: the only way to reach the mode shortcut is every flag false, i.e. the
        // eyedropper / a menu / a popover / compare / slideshow / fullscreen can never fall
        // through to Close.
        for menu in [false, true] {
            for pop in [false, true] {
                for dropper in [false, true] {
                    for cmp in [false, true] {
                        for slides in [false, true] {
                            for full in [false, true] {
                                if menu || pop || dropper || cmp || slides || full {
                                    assert_ne!(
                                        escape_target(menu, pop, dropper, cmp, slides, full),
                                        ModeShortcut
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    /// P3-2: the fullscreen snapshot. Leaving fullscreen either maximizes again (it was
    /// maximized) or returns to the exact rectangle captured on entry; corners are square
    /// in fullscreen / maximized and rounded only on a restored window.
    #[test]
    fn fullscreen_snapshot_restores_rect_or_maximized_and_square_corners() {
        let rect = WindowBox {
            left: 200,
            top: 120,
            right: 1160,
            bottom: 760,
        };
        assert_eq!(rect.width(), 960);
        assert_eq!(rect.height(), 640);
        // Restored window: restore plan is the exact saved rectangle.
        let restored = FullscreenSaved {
            rect,
            maximized: false,
            style: 0x800A_0000,
        };
        assert_eq!(
            fullscreen_restore_plan(&restored),
            RestorePlan::RestoreTo(rect)
        );
        // Maximized window: restore plan re-maximizes (the OS recomputes the same rect).
        let maximized = FullscreenSaved {
            rect,
            maximized: true,
            style: 0x800A_0000,
        };
        assert_eq!(fullscreen_restore_plan(&maximized), RestorePlan::Maximized);
        // WindowBox round-trips a RECT exactly (no DPI / inset drift on the way back).
        let r = RECT {
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
        };
        assert_eq!(WindowBox::from_rect(r), rect);
        // Corner preference: square while fullscreen, square while maximized, rounded when
        // restored and windowed.
        assert!(!corner_should_round(true, false), "fullscreen is square");
        assert!(
            !corner_should_round(true, true),
            "fullscreen over maximized is square"
        );
        assert!(!corner_should_round(false, true), "maximized is square");
        assert!(
            corner_should_round(false, false),
            "restored window is rounded"
        );
    }

    /// P3-2: slideshow state machine — start / pause / resume / stop, Space toggling, and
    /// the tick gate: a blocked stage (popover, editing mode, dirty edits…) auto-pauses
    /// instead of advancing; a paused or stopped slideshow never advances.
    #[test]
    fn slideshow_state_machine_pauses_on_blocked_stage() {
        let mut s = Slideshow::stopped();
        assert!(!s.active && !s.is_running());
        // Ticks before starting do nothing at all.
        assert_eq!(s.on_tick(true), SlideshowTick::Idle);
        assert!(!s.active);

        // F5: start at the configured interval, playing.
        s.start(3000);
        assert!(s.active && !s.paused && s.is_running());
        assert_eq!(s.interval_ms, 3000);
        // Clear stage → advance.
        assert_eq!(s.on_tick(true), SlideshowTick::Advance);
        assert!(s.is_running());
        // Blocked stage (e.g. a popover opened) → auto-pause, never advance.
        assert_eq!(s.on_tick(false), SlideshowTick::AutoPaused);
        assert!(s.active && s.paused && !s.is_running());
        // Paused is sticky: further ticks stay idle even when the stage is clear again.
        assert_eq!(s.on_tick(true), SlideshowTick::Idle);
        assert!(s.paused);
        // Space toggles: paused → playing (returns false = not paused any more) …
        assert!(!s.toggle_pause());
        assert!(s.is_running());
        assert_eq!(s.on_tick(true), SlideshowTick::Advance);
        // … and playing → paused (returns true = paused).
        assert!(s.toggle_pause());
        assert!(s.paused);
        assert_eq!(s.on_tick(true), SlideshowTick::Idle);
        // pause()/resume() report whether they changed anything.
        assert!(!s.pause(), "already paused");
        assert!(s.resume());
        assert!(!s.resume(), "already playing");
        // Stopping clears both flags; ticks are idle and pause/resume become no-ops.
        s.stop();
        assert!(!s.active && !s.paused && !s.is_running());
        assert_eq!(s.on_tick(true), SlideshowTick::Idle);
        assert!(!s.pause());
        assert!(!s.resume());
        assert!(
            !s.toggle_pause(),
            "toggle on a stopped slideshow stays unpaused"
        );
        assert!(!s.active);
        // Restarting resets a paused slideshow to playing with the new interval.
        s.start(5000);
        assert!(s.pause());
        s.start(2000);
        assert!(s.is_running());
        assert_eq!(s.interval_ms, 2000);
    }

    /// P3-2: the slideshow stage gate. Only View mode on a real multi-image folder with no
    /// popover / context menu / IME / eyedropper / modal and no unsaved edits is clear.
    #[test]
    fn slideshow_stage_requires_clear_view_folder() {
        let clear = SlideshowStage {
            view_mode: true,
            has_image: true,
            folder_count: 3,
            popover_open: false,
            context_menu_open: false,
            ime_active: false,
            eyedropper: false,
            dirty: false,
            modal_open: false,
            compare_active: false,
            stitch_open: false,
        };
        assert!(slideshow_stage_clear(clear));
        assert!(
            !slideshow_stage_clear(SlideshowStage {
                view_mode: false,
                ..clear
            }),
            "annotate / crop"
        );
        assert!(
            !slideshow_stage_clear(SlideshowStage {
                has_image: false,
                ..clear
            }),
            "welcome"
        );
        assert!(
            !slideshow_stage_clear(SlideshowStage {
                folder_count: 1,
                ..clear
            }),
            "single image"
        );
        assert!(
            !slideshow_stage_clear(SlideshowStage {
                folder_count: 0,
                ..clear
            }),
            "clipboard image"
        );
        assert!(
            !slideshow_stage_clear(SlideshowStage {
                popover_open: true,
                ..clear
            }),
            "popover open"
        );
        assert!(
            !slideshow_stage_clear(SlideshowStage {
                context_menu_open: true,
                ..clear
            }),
            "context menu"
        );
        assert!(
            !slideshow_stage_clear(SlideshowStage {
                ime_active: true,
                ..clear
            }),
            "IME box"
        );
        assert!(
            !slideshow_stage_clear(SlideshowStage {
                eyedropper: true,
                ..clear
            }),
            "eyedropper"
        );
        assert!(
            !slideshow_stage_clear(SlideshowStage {
                dirty: true,
                ..clear
            }),
            "unsaved edits"
        );
        assert!(
            !slideshow_stage_clear(SlideshowStage {
                modal_open: true,
                ..clear
            }),
            "modal dialog"
        );
        // P3-3: a fixed A/B compare never pages to another picture — the slideshow pauses.
        assert!(
            !slideshow_stage_clear(SlideshowStage {
                compare_active: true,
                ..clear
            }),
            "compare active"
        );
        assert!(
            !slideshow_stage_clear(SlideshowStage {
                stitch_open: true,
                ..clear
            }),
            "stitch dialog open"
        );
    }

    /// P3-4 fix: a borderless fullscreen window must never enter the native caption drag
    /// (it would be dragged off its monitor); a windowed window drags as before.
    #[test]
    fn fullscreen_never_starts_a_native_caption_drag() {
        assert!(
            can_begin_native_window_drag(false),
            "windowed: drag moves the window"
        );
        assert!(
            !can_begin_native_window_drag(true),
            "fullscreen: never a native caption drag"
        );
    }

    #[test]
    fn eyedropper_only_arms_in_view_mode_with_a_picture() {
        assert!(can_enter_eyedropper(EditorMode::View, true));
        // Annotate / Crop: the eyedropper is a View-mode tool only.
        assert!(!can_enter_eyedropper(EditorMode::Annotate, true));
        assert!(!can_enter_eyedropper(EditorMode::Crop, true));
        // Welcome screen: nothing to sample.
        assert!(!can_enter_eyedropper(EditorMode::View, false));
        assert!(!can_enter_eyedropper(EditorMode::Annotate, false));
    }

    /// P3-1: the monotonic load sequence. Every open gets a fresh, strictly increasing
    /// number; a result is only current while its number is still the latest issued, so a
    /// slow earlier decode that lands after the user switched pictures is dropped (and a
    /// `bump()` — clipboard paste / welcome — invalidates everything in flight).
    #[test]
    fn load_seq_drops_stale_decode_results() {
        let seq = LoadSeq::default();
        assert_eq!(seq.current(), 0);
        let a = seq.issue();
        let b = seq.issue();
        let c = seq.issue();
        assert_eq!((a, b, c), (1, 2, 3));
        assert_eq!(seq.current(), 3);
        // Results for the superseded loads (slow decodes finishing out of order) are stale.
        assert!(!seq.is_current(a));
        assert!(!seq.is_current(b));
        assert!(seq.is_current(c));
        // Only the newest result may be applied: simulate the completions arriving in the
        // worst order (c, then the old a and b) — exactly one survives.
        let mut applied = Vec::new();
        for (stamp, name) in [(c, "c"), (a, "a"), (b, "b")] {
            if seq.is_current(stamp) {
                applied.push(name);
            }
        }
        assert_eq!(applied, vec!["c"]);
        // A stale failure cannot clear the newer image either: it is filtered before the
        // result is even looked at (same `is_current` gate for Ok and Err).
        assert!(!seq.is_current(2));
        // bump() (clipboard paste / welcome) invalidates every in-flight decode…
        seq.bump();
        assert!(!seq.is_current(c));
        // …and the next open continues from a strictly larger number.
        let d = seq.issue();
        assert!(d > c);
        assert!(seq.is_current(d));
        // Clones share the same sequence (worker threads stamp with the issuer's numbers).
        let shared = seq.clone();
        assert_eq!(shared.current(), d);
        let e = shared.issue();
        assert!(seq.is_current(e));
        assert!(!seq.is_current(d));
    }

    /// P3-1: the loading pill only appears when a decode is STILL pending after the full
    /// 120 ms delay — small pictures (finished earlier) never flash it — and it is hidden
    /// the moment that same load finishes. A superseded load's late finish never hides the
    /// pill of the newer load.
    #[test]
    fn loading_hint_waits_120ms_and_clears_on_finish() {
        let mut hint = LoadingHint::default();
        // Nothing pending: a stray timer tick does nothing.
        assert_eq!(hint.on_timer(5_000), HintTick::Idle);
        assert!(!hint.finish(1));
        assert!(!hint.is_visible());

        // A load starts at t = 1000 ms.
        hint.begin(1, 1_000);
        assert!(!hint.is_visible());
        // A fast decode finishes at 1040 ms (before the timer): finish reports no pill,
        // and the timer firing afterwards stays idle (never flashes for a small image).
        assert!(!hint.finish(1));
        assert_eq!(hint.on_timer(1_200), HintTick::Idle);
        assert!(!hint.is_visible());

        // A slow decode: timer fires exactly at +120 ms → show.
        hint.begin(2, 2_000);
        assert_eq!(hint.on_timer(2_119), HintTick::ReArm(1));
        assert!(!hint.is_visible(), "must not show before 120 ms");
        assert_eq!(hint.on_timer(2_120), HintTick::Show);
        assert!(hint.is_visible());
        // Further timer ticks while visible are idle (shown once).
        assert_eq!(hint.on_timer(2_500), HintTick::Idle);
        // The decode finishes → finish reports the pill was visible so the host hides it.
        assert!(hint.finish(2));
        assert!(!hint.is_visible());
        assert!(
            !hint.finish(2),
            "second finish for the same load is a no-op"
        );
        assert_eq!(hint.on_timer(2_600), HintTick::Idle);

        // Early wake-up (timer coalescing): re-arms for the remainder instead of showing early.
        hint.begin(3, 3_000);
        assert_eq!(hint.on_timer(3_095), HintTick::ReArm(25));
        assert!(!hint.is_visible());

        // Superseded load: load 4 starts at 4000, load 5 replaces it at 4010.
        hint.begin(4, 4_000);
        hint.begin(5, 4_010);
        // The old load 4 finishing late is ignored: pill state of load 5 is untouched…
        assert!(!hint.finish(4));
        // …and the timer only measures load 5's own delay.
        assert_eq!(hint.on_timer(4_129), HintTick::ReArm(1));
        assert_eq!(hint.on_timer(4_130), HintTick::Show);
        assert!(hint.is_visible());
        // cancel() (clipboard paste / welcome) hides a visible pill and clears the state.
        assert!(hint.cancel());
        assert!(!hint.is_visible());
        assert!(!hint.cancel());
        assert_eq!(hint.on_timer(4_500), HintTick::Idle);

        // A new open request cancels the previous hint BEFORE it knows whether it is a
        // cache hit or a worker decode (request_open_path calls cancel_load_hint() right
        // after issuing the new sequence): a visible pill comes down at once, and a cached
        // hit's finish(seq) afterwards is a harmless no-op.
        hint.begin(6, 6_000);
        assert_eq!(hint.on_timer(6_120), HintTick::Show);
        assert!(hint.is_visible());
        assert!(
            hint.cancel(),
            "the new request hides the previous load's visible pill"
        );
        assert!(
            !hint.finish(7),
            "a cached hit's finish has no pending hint to hide"
        );
        assert_eq!(
            hint.on_timer(6_200),
            HintTick::Idle,
            "the superseded timer can never re-show it"
        );
        // A fresh worker decode then arms its own hint with its own delay.
        hint.begin(8, 6_300);
        assert_eq!(hint.on_timer(6_419), HintTick::ReArm(1));
        assert_eq!(hint.on_timer(6_420), HintTick::Show);
        assert!(hint.finish(8));
        assert!(!hint.is_visible());
    }

    #[test]
    fn crop_handles_cover_all_corners_and_edges_with_rotation_aware_cursors() {
        let crop = RectF {
            x: 100.0,
            y: 50.0,
            w: 200.0,
            h: 100.0,
        };
        assert_eq!(
            hit_test_crop_handle(crop, PointF { x: 100.0, y: 50.0 }, 8.0),
            Some(CropHandle::TopLeft)
        );
        assert_eq!(
            hit_test_crop_handle(crop, PointF { x: 300.0, y: 50.0 }, 8.0),
            Some(CropHandle::TopRight)
        );
        assert_eq!(
            hit_test_crop_handle(crop, PointF { x: 200.0, y: 50.0 }, 8.0),
            Some(CropHandle::Top)
        );
        assert_eq!(
            hit_test_crop_handle(crop, PointF { x: 200.0, y: 150.0 }, 8.0),
            Some(CropHandle::Bottom)
        );
        assert_eq!(
            hit_test_crop_handle(crop, PointF { x: 100.0, y: 100.0 }, 8.0),
            Some(CropHandle::Left)
        );
        assert_eq!(
            hit_test_crop_handle(crop, PointF { x: 300.0, y: 100.0 }, 8.0),
            Some(CropHandle::Right)
        );
        assert_eq!(
            hit_test_crop_handle(crop, PointF { x: 200.0, y: 100.0 }, 8.0),
            None
        );

        // Edge resize adjusts only the targeted edge in free aspect mode.
        let grown = resize_crop_handle(
            crop,
            CropHandle::Bottom,
            PointF { x: 200.0, y: 220.0 },
            None,
            400.0,
            300.0,
        );
        assert_eq!(grown.x, 100.0);
        assert_eq!(grown.y, 50.0);
        assert_eq!(grown.w, 200.0);
        assert_eq!(grown.h, 170.0);

        // Cursor orientation respects rotation and horizontal flip.
        assert_eq!(
            crop_handle_cursor(CropHandle::TopLeft, 0, false),
            CanvasCursor::SizeNWSE
        );
        assert_eq!(
            crop_handle_cursor(CropHandle::TopLeft, 1, false),
            CanvasCursor::SizeNESW
        );
        assert_eq!(
            crop_handle_cursor(CropHandle::TopLeft, 0, true),
            CanvasCursor::SizeNESW
        );
        assert_eq!(
            crop_handle_cursor(CropHandle::TopLeft, 1, true),
            CanvasCursor::SizeNWSE
        );
        assert_eq!(
            crop_handle_cursor(CropHandle::Top, 0, false),
            CanvasCursor::SizeNS
        );
        assert_eq!(
            crop_handle_cursor(CropHandle::Top, 1, false),
            CanvasCursor::SizeWE
        );
        assert_eq!(
            handle_kind_cursor(HandleKind::Left, 0, false),
            CanvasCursor::SizeWE
        );
        assert_eq!(
            handle_kind_cursor(HandleKind::Left, 1, false),
            CanvasCursor::SizeNS
        );
        assert_eq!(
            handle_kind_cursor(HandleKind::ArrowEnd, 1, true),
            CanvasCursor::Move
        );
    }

    #[test]
    fn rect_box_edge_handles_and_canvas_offset_shift_work_cleanly() {
        let mut doc = AnnotationDocument::default();
        let id = doc.add_item(AnnotationKind::RectBox {
            rect: RectF {
                x: 20.0,
                y: 30.0,
                w: 100.0,
                h: 60.0,
            },
            shape: crate::editor::document::BoxShape::Rounded,
            color_rgb: 0xF43F5E,
            stroke_width: 4.0,
        });
        assert_eq!(
            doc.hit_test_handle(PointF { x: 70.0, y: 90.0 }, 8.0),
            Some((id, HandleKind::Bottom))
        );
        doc.items[0].apply_handle_drag(HandleKind::Right, PointF { x: 160.0, y: 60.0 });
        assert_eq!(doc.items[0].bounding_box().w, 140.0);

        // Stitching onto top/left shifts existing annotations with the base image.
        doc.shift_for_canvas_offset(50.0, 80.0);
        let bb = doc.items[0].bounding_box();
        assert_eq!((bb.x, bb.y), (70.0, 110.0));
        doc.unsaved_canvas = true;
        assert!(doc.has_unsaved_edits());
        doc.mark_saved();
        assert!(!doc.has_unsaved_edits());

        // Identical-size paste starts with a subtle cascade offset that reveals the base
        // image underneath without triggering a premature edge snap.
        let (px, py) = initial_paste_overlay_pos(1920.0, 1080.0, 1920.0, 1080.0);
        assert!(px > 0.0 && py > 0.0);
        assert_eq!(
            stitch::detect_stitch_edge(1920.0, 1080.0, px, py, 1920.0, 1080.0, 0.45, None),
            None
        );

        // Detaching bottom tile B (1920x1080) from a 1920x2160 vertical stitch preserves
        // exact screen position of base tile A (1920x1080 at y=0) with zero jump.
        let (new_pan_x, new_pan_y) =
            restitch_zero_jump_pan(1920.0, 2160.0, 0.0, 0.0, 1920.0, 1080.0, 0.5, 0.0, 0.0);
        assert_eq!((new_pan_x, new_pan_y), (0.0, -270.0));
        // Screen Y of A's top-left (y=0) before: (0 - 1080)*0.5 + vh/2 + 0 = vh/2 - 540
        // Screen Y of A's top-left (y=0) after : (0 - 540)*0.5 + vh/2 - 270 = vh/2 - 540
        assert_eq!((0.0 - 540.0) * 0.5 + new_pan_y, (0.0 - 1080.0) * 0.5);
    }
}
