using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Media.Effects;
using System.Windows.Media.Imaging;
using System.Windows.Shapes;
using System.Windows.Shell;
using System.Windows.Threading;
using IOPath = System.IO.Path;
using ShapePath = System.Windows.Shapes.Path;

[assembly: AssemblyTitle("琉璃看图安装向导")]
[assembly: AssemblyDescription("琉璃看图原生液态玻璃安装界面")]
[assembly: AssemblyCompany("GlassView")]
[assembly: AssemblyProduct("琉璃看图")]
[assembly: AssemblyVersion("0.3.4.0")]
[assembly: AssemblyFileVersion("0.3.4.0")]
[assembly: AssemblyInformationalVersion("0.3.4")]

namespace GlassView.Setup
{
    internal static class Program
    {
        [STAThread]
        private static int Main(string[] args)
        {
            var options = new UiOptions();
            try
            {
                bool first;
                using (var instance = new System.Threading.Mutex(true, @"Local\GlassViewSetup-8D6E49F1", out first))
                {
                    if (!first) return 2;
                    // In-app upgrades pass directly through, including /RESTORE_IMAGE.
                    if (Array.Exists(args, a => a.Equals("/VERYSILENT", StringComparison.OrdinalIgnoreCase)
                                             || a.Equals("/SILENT", StringComparison.OrdinalIgnoreCase)))
                    {
                        using (var engine = new InstallEngine()) return engine.Run(args);
                    }
                    options.Parse(args);
                    if (options.RenderDir != "") return UiOptions.TryRenderBatch(options) ? 0 : 2;
                    var app = new Application { ShutdownMode = ShutdownMode.OnMainWindowClose };
                    var model = new UiModel
                    {
                        Version = options.Version,
                        InstallPath = options.InstallPath,
                        InstalledVersion = options.InstalledVersion,
                        PassiveUpdate = options.PassiveUpdate,
                        RestoreImage = options.RestoreImage,
                        FromVersion = options.FromVersion
                    };
                    model.RefreshInstallMode();
                    using (var shell = new InstallerShell(options, model))
                        app.Run(shell.OwnerWindow);
                    return options.ExitCode;
                }
            }
            catch (Exception ex) { options.WriteTrace("fatal " + ex); return 4; }
        }
    }

    // The interactive process owns the only wizard. Inno is extracted on demand
    // and reports completion through its exit code.
    internal sealed class InstallEngine : IDisposable
    {
        private readonly string folder = IOPath.Combine(IOPath.GetTempPath(), "GlassViewSetup-" + Guid.NewGuid().ToString("N"));
        private string Exe { get { return IOPath.Combine(folder, "GlassViewEngine.exe"); } }
        public Action Extracted;

        public InstallEngine() { Directory.CreateDirectory(folder); }

        public int Run(params string[] args)
        {
            using (var data = Assembly.GetExecutingAssembly().GetManifestResourceStream("GlassViewEngine.exe"))
            using (var output = new FileStream(Exe, FileMode.CreateNew, FileAccess.Write))
                data.CopyTo(output);
            if (Extracted != null) Extracted();
            var start = new ProcessStartInfo(Exe, string.Join(" ", Array.ConvertAll(args, Quote)))
            {
                UseShellExecute = false,
                CreateNoWindow = true
            };
            using (var engine = Process.Start(start))
            {
                engine.WaitForExit();
                return engine.ExitCode;
            }
        }

        // Preserve quotes and trailing backslashes in Windows command-line arguments.
        private static string Quote(string arg)
        {
            var result = new StringBuilder("\"");
            int slashes = 0;
            foreach (char c in arg)
            {
                if (c == '\\') { slashes++; continue; }
                result.Append('\\', c == '"' ? 2 * slashes + 1 : slashes).Append(c);
                slashes = 0;
            }
            return result.Append('\\', slashes * 2).Append('"').ToString();
        }

        public void Dispose()
        {
            try { File.Delete(Exe); Directory.Delete(folder); }
            catch (IOException) { }
            catch (UnauthorizedAccessException) { }
        }
    }

    internal sealed class UiOptions
    {
        public readonly string Version = ReadAssemblyVersion();
        public string InstallPath = "", InstalledVersion = "", RenderDir = "";

        private static string ReadAssemblyVersion()
        {
            var asm = Assembly.GetExecutingAssembly();
            var attr = Attribute.GetCustomAttribute(asm, typeof(AssemblyInformationalVersionAttribute)) as AssemblyInformationalVersionAttribute;
            if (attr != null && !string.IsNullOrWhiteSpace(attr.InformationalVersion))
                return attr.InformationalVersion.Trim().TrimStart('v', 'V');
            return asm.GetName().Version.ToString(3);
        }
        public bool PassiveUpdate;
        public string RestoreImage = "", FromVersion = "";
        public int ExitCode = 2;
        private readonly string trace = Environment.GetEnvironmentVariable("GLASSVIEW_SETUP_TRACE");

        public void Parse(string[] args)
        {
            const string key = @"HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Uninstall\{8D6E49F1-4E53-4E2A-9B3C-6F9C4A0188B2}_is1";
            InstallPath = (Microsoft.Win32.Registry.GetValue(key, "InstallLocation", "") as string ?? "").TrimEnd('\\');
            InstalledVersion = (Microsoft.Win32.Registry.GetValue(key, "DisplayVersion", "") as string ?? "").Trim().TrimStart('v', 'V');
            foreach (string a in args)
            {
                if (a.StartsWith("/DIR=", StringComparison.OrdinalIgnoreCase)) InstallPath = a.Substring(5).Trim('"').TrimEnd('\\');
                else if (a.StartsWith("--render=", StringComparison.Ordinal)) RenderDir = a.Substring(9);
                else if (a.Equals("/PASSIVE_UPDATE", StringComparison.OrdinalIgnoreCase)) PassiveUpdate = true;
                else if (a.StartsWith("/RESTORE_IMAGE=", StringComparison.OrdinalIgnoreCase)) RestoreImage = a.Substring(15).Trim('"');
                else if (a.StartsWith("/FROM_VERSION=", StringComparison.OrdinalIgnoreCase)) FromVersion = a.Substring(14).Trim().TrimStart('v', 'V');
            }
            if (string.IsNullOrWhiteSpace(InstalledVersion))
                InstalledVersion = DetectExeVersion(InstallPath);
            if (string.IsNullOrWhiteSpace(FromVersion))
                FromVersion = InstalledVersion;
        }

        public static string DetectExeVersion(string dir)
        {
            if (string.IsNullOrWhiteSpace(dir)) return "";
            try
            {
                string exe = IOPath.Combine(dir, "glassview.exe");
                if (!File.Exists(exe)) return "";
                var vi = FileVersionInfo.GetVersionInfo(exe);
                string pv = (vi.ProductVersion ?? "").Trim().TrimStart('v', 'V');
                if (!string.IsNullOrWhiteSpace(pv)) return pv;
                return vi.FileMajorPart + "." + vi.FileMinorPart + "." + vi.FileBuildPart;
            }
            catch { return ""; }
        }

        public static int CompareSemVer(string left, string right)
        {
            string a = (left ?? "").Trim().TrimStart('v', 'V');
            string b = (right ?? "").Trim().TrimStart('v', 'V');
            if (a.Length == 0 && b.Length == 0) return 0;
            if (a.Length == 0) return -1;
            if (b.Length == 0) return 1;
            int aPlus = a.IndexOf('+'); if (aPlus >= 0) a = a.Substring(0, aPlus);
            int bPlus = b.IndexOf('+'); if (bPlus >= 0) b = b.Substring(0, bPlus);
            string aPre = "", bPre = "";
            int aDash = a.IndexOf('-'); if (aDash >= 0) { aPre = a.Substring(aDash + 1); a = a.Substring(0, aDash); }
            int bDash = b.IndexOf('-'); if (bDash >= 0) { bPre = b.Substring(bDash + 1); b = b.Substring(0, bDash); }
            string[] ap = a.Split('.');
            string[] bp = b.Split('.');
            for (int i = 0; i < 3; i++)
            {
                long av = 0, bv = 0;
                if (i < ap.Length) long.TryParse(ap[i], out av);
                if (i < bp.Length) long.TryParse(bp[i], out bv);
                if (av != bv) return av > bv ? 1 : -1;
            }
            if (aPre.Length == 0 && bPre.Length == 0) return 0;
            if (aPre.Length == 0) return 1;
            if (bPre.Length == 0) return -1;
            string[] asg = aPre.Split('.');
            string[] bsg = bPre.Split('.');
            int n = Math.Max(asg.Length, bsg.Length);
            for (int i = 0; i < n; i++)
            {
                if (i >= asg.Length) return -1;
                if (i >= bsg.Length) return 1;
                long an, bn;
                bool aNum = long.TryParse(asg[i], out an);
                bool bNum = long.TryParse(bsg[i], out bn);
                if (aNum && bNum) { if (an != bn) return an > bn ? 1 : -1; }
                else if (aNum != bNum) return aNum ? -1 : 1;
                else { int c = string.CompareOrdinal(asg[i], bsg[i]); if (c != 0) return c; }
            }
            return 0;
        }

        public static List<string> FindLockingProcesses(string filePath)
        {
            var names = new List<string>();
            if (string.IsNullOrWhiteSpace(filePath) || !File.Exists(filePath)) return names;
            uint handle = 0;
            string key = Guid.NewGuid().ToString("N");
            try
            {
                if (RmStartSession(out handle, 0, key) != 0) return names;
                string[] files = { filePath };
                if (RmRegisterResources(handle, (uint)files.Length, files, 0, null, 0, null) != 0) return names;
                uint needed = 0, count = 0, reasons = 0;
                int res = RmGetList(handle, out needed, ref count, null, ref reasons);
                if (res == 234 && needed > 0) // ERROR_MORE_DATA
                {
                    var infos = new RM_PROCESS_INFO[needed];
                    count = needed;
                    if (RmGetList(handle, out needed, ref count, infos, ref reasons) == 0)
                    {
                        for (int i = 0; i < count; i++)
                        {
                            string appName = (infos[i].strAppName ?? "").Trim();
                            if (appName.Length > 0 && !names.Contains(appName)) names.Add(appName);
                        }
                    }
                }
            }
            catch { }
            finally { if (handle != 0) { try { RmEndSession(handle); } catch { } } }
            return names;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct RM_UNIQUE_PROCESS { public int dwProcessId; public System.Runtime.InteropServices.ComTypes.FILETIME ProcessStartTime; }

        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
        private struct RM_PROCESS_INFO
        {
            public RM_UNIQUE_PROCESS Process;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 256)] public string strAppName;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 64)] public string strServiceShortName;
            public int ApplicationType;
            public uint AppStatus;
            public uint TSSessionId;
            [MarshalAs(UnmanagedType.Bool)] public bool bRestartable;
        }

        [DllImport("rstrtmgr.dll", CharSet = CharSet.Unicode)]
        private static extern int RmStartSession(out uint pSessionHandle, int dwSessionFlags, string strSessionKey);
        [DllImport("rstrtmgr.dll", CharSet = CharSet.Unicode)]
        private static extern int RmRegisterResources(uint pSessionHandle, uint nFiles, string[] rgsFilenames, uint nApplications, RM_UNIQUE_PROCESS[] rgApplications, uint nServices, string[] rgsServiceNames);
        [DllImport("rstrtmgr.dll")]
        private static extern int RmGetList(uint dwSessionHandle, out uint pnProcInfoNeeded, ref uint pnProcInfo, [In, Out] RM_PROCESS_INFO[] rgAffectedApps, ref uint lpdwRebootReasons);
        [DllImport("rstrtmgr.dll")]
        private static extern int RmEndSession(uint pSessionHandle);

        public void WriteTrace(string text)
        {
            if (string.IsNullOrEmpty(trace)) return;
            try { File.AppendAllText(trace, DateTime.Now.ToString("HH:mm:ss.fff") + " " + text + "\r\n", Encoding.UTF8); }
            catch (IOException) { }
            catch (UnauthorizedAccessException) { }
        }

        public static bool TryRenderBatch(UiOptions o)
        {
            Directory.CreateDirectory(o.RenderDir);
            string specs = Environment.GetEnvironmentVariable("GLASSVIEW_RENDER_SPECS") ?? "01,02,03,04,05";
            string defaultTheme = (Environment.GetEnvironmentVariable("GLASSVIEW_RENDER_THEME") ?? "").Trim().ToLowerInvariant();
            foreach (string raw in specs.Split(','))
            {
                string spec = raw.Trim();
                if (spec.Length == 0) continue;
                bool? forcedLight = defaultTheme == "light" ? (bool?)true : (defaultTheme == "dark" ? (bool?)false : null);
                string baseSpec = spec;
                if (baseSpec.EndsWith("-light", StringComparison.OrdinalIgnoreCase))
                {
                    forcedLight = true;
                    baseSpec = baseSpec.Substring(0, baseSpec.Length - 6);
                }
                else if (baseSpec.EndsWith("-dark", StringComparison.OrdinalIgnoreCase))
                {
                    forcedLight = false;
                    baseSpec = baseSpec.Substring(0, baseSpec.Length - 5);
                }

                var state = new UiModel
                {
                    Version = o.Version,
                    Preview = true,
                    InstallPath = @"C:\Users\Administrator\AppData\Local\Programs\GlassView",
                    InstallPathDisplay = @"%LOCALAPPDATA%\Programs\GlassView",
                    LightTheme = forcedLight ?? NativeWindow.IsWindowsLightTheme()
                };
                if (baseSpec == "01upgrade")
                {
                    state.InstalledVersion = "0.3.0";
                    state.FromVersion = "0.3.0";
                    state.RefreshInstallMode();
                }
                else if (baseSpec == "01newer")
                {
                    state.InstalledVersion = "9.9.9";
                    state.RefreshInstallMode();
                }
                else if (baseSpec == "02") state.CardExpanded = true;
                else if (baseSpec == "02off") { state.CardExpanded = true; state.DesktopShortcut = false; state.ContextMenu = false; }
                else if (baseSpec == "03passive")
                {
                    state.PassiveUpdate = true; state.FromVersion = "0.3.0"; state.State = AppView.Installing; state.Progress = 64; state.ProgressText = "正在写入程序文件…";
                }
                else if (baseSpec == "03" || baseSpec.StartsWith("03", StringComparison.Ordinal))
                {
                    state.State = AppView.Installing; state.Progress = 68; state.ProgressText = "正在登记图片格式…";
                    if (baseSpec == "03zero") state.Progress = 0;
                    if (baseSpec == "033") state.Progress = 33;
                    if (baseSpec == "03100") state.Progress = 100;
                }
                else if (baseSpec == "04") { state.State = AppView.Completed; state.Progress = 100; }
                else if (baseSpec == "05" || baseSpec == "05other" || baseSpec == "05scan" || baseSpec == "05all")
                {
                    state.State = AppView.Completed; state.Progress = 100; state.AssocVisible = true;
                    if (baseSpec == "05scan") { state.AssociationsLoaded = false; }
                    else if (baseSpec == "05all")
                    {
                        state.AssociationsLoaded = true;
                        state.Associations = new List<AssociationRow>
                        {
                            new AssociationRow(".jpg", "琉璃看图", true, "matched"),
                            new AssociationRow(".jpeg", "琉璃看图", true, "matched"),
                            new AssociationRow(".png", "琉璃看图", true, "matched"),
                            new AssociationRow(".webp", "琉璃看图", true, "matched")
                        };
                    }
                    else
                    {
                        state.AssociationsLoaded = true;
                        state.Associations = baseSpec == "05" ? new List<AssociationRow>
                        {
                            new AssociationRow(".jpg", "琉璃看图", true, "matched"),
                            new AssociationRow(".jpeg", "琉璃看图", true, "matched"),
                            new AssociationRow(".png", "照片", false, "other"),
                            new AssociationRow(".webp", "照片", false, "other")
                        } : new List<AssociationRow>
                        {
                            new AssociationRow(".jpg", "照片", false, "other"),
                            new AssociationRow(".jpeg", "尚未指定", false, "other"),
                            new AssociationRow(".png", "照片", false, "other"),
                            new AssociationRow(".webp", "尚未指定", false, "other")
                        };
                    }
                }
                else if (baseSpec == "06fail")
                {
                    state.State = AppView.Failed;
                    state.ErrorMessage = "安装文件暂时被占用，请关闭正在运行的琉璃看图窗口后重试。";
                }
                else if (baseSpec == "07cancel")
                {
                    state.State = AppView.Installing; state.Progress = 33; state.Cancelling = true;
                }
                using (var shell = new InstallerShell(o, state))
                    shell.RenderToFile(IOPath.Combine(o.RenderDir, spec + ".png"));
            }
            return true;
        }
    }

    internal enum AppView { Welcome, Installing, Completed, Failed }
    internal enum InstallMode { Fresh, Upgrade, NewerInstalled }

    internal sealed class AssociationRow
    {
        public string Extension, AppName, State;
        public bool IsGlassView;
        public AssociationRow(string ext, string app, bool gv, string state)
        {
            Extension = ext; AppName = app; IsGlassView = gv; State = state;
        }
    }

    internal sealed class UiModel : INotifyPropertyChanged
    {
        public bool Preview;
        public bool LightTheme;
        public bool ThemePinnedByUser;
        public AppView State = AppView.Welcome;
        public InstallMode Mode = InstallMode.Fresh;
        public bool PassiveUpdate;
        public string Version = "0.0.0", InstalledVersion = "", FromVersion = "", RestoreImage = "";
        public string InstallPath = "", InstallPathDisplay = "";
        public bool CardExpanded, DesktopShortcut = true, ContextMenu = true;
        public int Progress;
        public string ProgressText = "正在安装琉璃看图", ErrorMessage = "", FailTitle = "安装未完成";
        public bool FailIsLock;
        public bool Cancelling, AssocVisible, AssociationsLoaded, AssocScanning;
        public string AssocScanMessage = "正在读取 Windows 中的当前设置…";
        public List<AssociationRow> Associations = new List<AssociationRow>();
        public event PropertyChangedEventHandler PropertyChanged;
        public void Raise(string name) { if (PropertyChanged != null) PropertyChanged(this, new PropertyChangedEventArgs(name)); }

        public void RefreshInstallMode()
        {
            if (string.IsNullOrWhiteSpace(InstalledVersion))
            {
                Mode = InstallMode.Fresh;
                return;
            }
            int cmp = UiOptions.CompareSemVer(InstalledVersion, Version);
            if (cmp > 0) Mode = InstallMode.NewerInstalled;
            else Mode = InstallMode.Upgrade;
        }
    }

    /// <summary>Matches GlassView's Win11 DWM Acrylic → Win10 Legacy Acrylic → Translucent Substrate cascade.</summary>
    internal static class NativeWindow
    {
        private const int DWMWA_USE_IMMERSIVE_DARK_MODE = 20;
        private const int DWMWA_WINDOW_CORNER_PREFERENCE = 33;
        private const int DWMWA_BORDER_COLOR = 34;
        private const int DWMWA_SYSTEMBACKDROP_TYPE = 38;
        private const int DWMWCP_ROUND = 2;
        private const int DWMSBT_TRANSIENTWINDOW = 3; // DWM Acrylic (exact match to src/app/window.rs)
        private const int WCA_ACCENT_POLICY = 19;
        private const int ACCENT_ENABLE_ACRYLICBLURBEHIND = 4;

        [StructLayout(LayoutKind.Sequential)]
        private struct MARGINS { public int Left, Right, Top, Bottom; }

        [StructLayout(LayoutKind.Sequential)]
        private struct AccentPolicy
        {
            public int AccentState;
            public int AccentFlags;
            public uint GradientColor;
            public int AnimationId;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct WindowCompositionAttribData
        {
            public int Attribute;
            public IntPtr Data;
            public int SizeOfData;
        }

        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
        private struct OsVersionInfo
        {
            public uint Size, Major, Minor, Build, Platform;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string Csd;
        }

        [DllImport("dwmapi.dll")]
        private static extern int DwmSetWindowAttribute(IntPtr hwnd, int attr, ref int value, int size);

        [DllImport("dwmapi.dll")]
        private static extern int DwmExtendFrameIntoClientArea(IntPtr hwnd, ref MARGINS margins);

        [DllImport("user32.dll")]
        private static extern int SetWindowCompositionAttribute(IntPtr hwnd, ref WindowCompositionAttribData data);

        [DllImport("user32.dll", EntryPoint = "GetWindowLong")]
        private static extern int GetWindowLong32(IntPtr hwnd, int index);
        [DllImport("user32.dll", EntryPoint = "GetWindowLongPtr")]
        private static extern IntPtr GetWindowLongPtr64(IntPtr hwnd, int index);
        [DllImport("user32.dll", EntryPoint = "SetWindowLong")]
        private static extern int SetWindowLong32(IntPtr hwnd, int index, int value);
        [DllImport("user32.dll", EntryPoint = "SetWindowLongPtr")]
        private static extern IntPtr SetWindowLongPtr64(IntPtr hwnd, int index, IntPtr value);
        [DllImport("user32.dll")]
        private static extern bool SetWindowPos(IntPtr hwnd, IntPtr after, int x, int y, int cx, int cy, uint flags);

        private const int GWL_STYLE = -16;
        private const long WS_CAPTION = 0x00C00000L;
        private const long WS_SYSMENU = 0x00080000L;
        private const long WS_MAXIMIZEBOX = 0x00010000L;
        private const long WS_MINIMIZEBOX = 0x00020000L;
        private const uint SWP_NOSIZE = 0x0001;
        private const uint SWP_NOMOVE = 0x0002;
        private const uint SWP_NOZORDER = 0x0004;
        private const uint SWP_FRAMECHANGED = 0x0020;

        /// <summary>Strips native Win32 caption/sysmenu bits so Windows 11 DWM never paints ghost □/× caption buttons.</summary>
        public static void EnsureFramelessStyle(IntPtr hwnd)
        {
            if (hwnd == IntPtr.Zero) return;
            try
            {
                long style = IntPtr.Size == 8 ? GetWindowLongPtr64(hwnd, GWL_STYLE).ToInt64() : GetWindowLong32(hwnd, GWL_STYLE);
                long next = (style & ~(WS_CAPTION | WS_SYSMENU | WS_MAXIMIZEBOX)) | WS_MINIMIZEBOX;
                if (next != style)
                {
                    if (IntPtr.Size == 8) SetWindowLongPtr64(hwnd, GWL_STYLE, new IntPtr(next));
                    else SetWindowLong32(hwnd, GWL_STYLE, (int)next);
                    SetWindowPos(hwnd, IntPtr.Zero, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED);
                }
            }
            catch { }
        }

        [DllImport("ntdll.dll")]
        private static extern int RtlGetVersion(ref OsVersionInfo info);

        public static uint WindowsBuild
        {
            get
            {
                try
                {
                    var info = new OsVersionInfo { Size = (uint)Marshal.SizeOf(typeof(OsVersionInfo)) };
                    if (RtlGetVersion(ref info) == 0) return info.Build;
                }
                catch { }
                return (uint)Environment.OSVersion.Version.Build;
            }
        }

        public static bool IsWindowsLightTheme()
        {
            try
            {
                object val = Microsoft.Win32.Registry.GetValue(
                    @"HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
                    "AppsUseLightTheme", 0);
                if (val is int) return ((int)val) != 0;
            }
            catch { }
            return false;
        }

        /// <summary>Returns true when a live OS acrylic backdrop is active behind the client area.</summary>
        public static bool ApplyBackdrop(IntPtr hwnd, bool lightTheme)
        {
            if (hwnd == IntPtr.Zero) return false;
            try
            {
                var margins = new MARGINS { Left = -1, Right = -1, Top = -1, Bottom = -1 };
                DwmExtendFrameIntoClientArea(hwnd, ref margins);
            }
            catch { }

            try
            {
                int corner = DWMWCP_ROUND;
                DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, ref corner, sizeof(int));
            }
            catch { }

            try
            {
                // Subtle theme-matched DWM outer hairline (COLORREF = 0x00BBGGRR)
                int borderColor = lightTheme ? 0x00DCE4F0 : 0x002B221D;
                DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, ref borderColor, sizeof(int));
            }
            catch { }

            try
            {
                int dark = lightTheme ? 0 : 1;
                DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, ref dark, sizeof(int));
            }
            catch { }

            if (WindowsBuild >= 22621)
            {
                try
                {
                    int backdrop = DWMSBT_TRANSIENTWINDOW;
                    if (DwmSetWindowAttribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, ref backdrop, sizeof(int)) == 0)
                        return true;
                }
                catch { }
            }

            try
            {
                var accent = new AccentPolicy
                {
                    AccentState = ACCENT_ENABLE_ACRYLICBLURBEHIND,
                    AccentFlags = 2,
                    GradientColor = lightTheme ? 0xCCFAF2EDu : 0xCC18110Eu,
                    AnimationId = 0
                };
                int size = Marshal.SizeOf(accent);
                IntPtr ptr = Marshal.AllocHGlobal(size);
                try
                {
                    Marshal.StructureToPtr(accent, ptr, false);
                    var data = new WindowCompositionAttribData
                    {
                        Attribute = WCA_ACCENT_POLICY,
                        Data = ptr,
                        SizeOfData = size
                    };
                    if (SetWindowCompositionAttribute(hwnd, ref data) != 0)
                        return true;
                }
                finally { Marshal.FreeHGlobal(ptr); }
            }
            catch { }

            return false;
        }
    }

    /// <summary>Exact GlassView Apple Liquid Glass design tokens (mirrored from ui/index.html & src/render/device.rs).</summary>
    internal sealed class GlassTheme
    {
        public static readonly FontFamily UiFont = new FontFamily("Segoe UI Variable Text, Microsoft YaHei UI, Segoe UI");
        public static readonly FontFamily MonoFont = new FontFamily("Cascadia Mono, Consolas, Microsoft YaHei UI");

        public static readonly GlassTheme Dark = BuildDark();
        public static readonly GlassTheme Light = BuildLight();

        public bool IsLight;
        public Brush CanvasBackdropLive;
        public Brush CanvasBackdropSolid;
        public Brush AmbientGlowTop;
        public Brush AmbientGlowBottom;
        public Brush WindowRim;

        public Brush GlassClearBg;
        public Brush GlassClearOuterBorder;
        public Brush GlassClearTopRim;
        public Brush GlassClearLeftRim;
        public Brush GlassClearBottomRim;

        public Brush GlassRegularBg;
        public Brush GlassRegularOuterBorder;
        public Brush GlassRegularTopRim;
        public Brush GlassRegularLeftRim;
        public Brush GlassRegularBottomRim;

        public Color LensingInnerColor;
        public Color LensingMidColor;

        public Brush SubCardBg;
        public Brush SubCardBorder;
        public Brush Hairline;

        public Brush TextPrimary;
        public Brush TextSecondary;
        public Brush TextMuted;
        public Brush TextFaint;

        public Brush AccentBrush;
        public Brush AccentGrad;
        public Brush AccentGradHover;
        public Brush AccentSoftBg;
        public Brush AccentSoftHoverBg;
        public Brush AccentSoftBorder;
        public Brush LogoGrad;
        public Brush TagBg;
        public Brush TagFg;
        public Brush ChipBg;
        public Brush ChipBorder;
        public Brush SecondaryBtnBg;
        public Brush SecondaryBtnHoverBg;
        public Brush SecondaryBtnBorder;
        public Brush IconHoverBg;
        public Brush DangerBrush;
        public Brush DangerSoftBg;
        public Brush SuccessBrush;
        public Brush SuccessSoftBg;
        public Brush SuccessBadgeBorder;

        public Brush InputBg;
        public Brush InputBorder;
        public Brush InputFocusBorder;

        public Brush SwitchOffBg;
        public Brush SwitchOnBg;
        public Brush ProgressTrackBg;

        public Color CardShadowColor;
        public double CardShadowOpacity;
        public Color PillShadowColor;
        public double PillShadowOpacity;

        private static SolidColorBrush Solid(byte a, byte r, byte g, byte b)
        {
            var brush = new SolidColorBrush(Color.FromArgb(a, r, g, b));
            brush.Freeze();
            return brush;
        }
        private static SolidColorBrush Solid(byte r, byte g, byte b) { return Solid(255, r, g, b); }

        private static LinearGradientBrush Grad(Point start, Point end, params Tuple<double, Color>[] stops)
        {
            var lg = new LinearGradientBrush { StartPoint = start, EndPoint = end };
            foreach (var s in stops) lg.GradientStops.Add(new GradientStop(s.Item2, s.Item1));
            lg.Freeze();
            return lg;
        }

        private static RadialGradientBrush Radial(Point center, double rx, double ry, Color inner, Color outer)
        {
            var rg = new RadialGradientBrush
            {
                Center = center,
                GradientOrigin = center,
                RadiusX = rx,
                RadiusY = ry
            };
            rg.GradientStops.Add(new GradientStop(inner, 0));
            rg.GradientStops.Add(new GradientStop(outer, 1));
            rg.Freeze();
            return rg;
        }

        private static GlassTheme BuildDark()
        {
            return new GlassTheme
            {
                IsLight = false,
                // Matches src/render/device.rs welcome screen opacity: 0.78 * 0.72 = 0.56 (alpha 143)
                CanvasBackdropLive = Solid(143, 14, 17, 24),
                CanvasBackdropSolid = Grad(new Point(0, 0), new Point(1, 1),
                    Tuple.Create(0.0, Color.FromRgb(12, 16, 24)),
                    Tuple.Create(0.50, Color.FromRgb(15, 19, 29)),
                    Tuple.Create(1.0, Color.FromRgb(10, 14, 22))),
                AmbientGlowTop = Radial(new Point(0.22, 0.14), 0.56, 0.54,
                    Color.FromArgb(52, 56, 189, 248), Color.FromArgb(0, 56, 189, 248)),
                AmbientGlowBottom = Radial(new Point(0.84, 0.88), 0.54, 0.52,
                    Color.FromArgb(46, 37, 99, 235), Color.FromArgb(0, 37, 99, 235)),
                WindowRim = Solid(36, 255, 255, 255),

                // Exact .glass-clear (160deg smoked liquid glass + directional specular bevels)
                GlassClearBg = Grad(new Point(0, 0), new Point(0.22, 1),
                    Tuple.Create(0.0, Color.FromArgb(182, 22, 27, 40)),
                    Tuple.Create(1.0, Color.FromArgb(166, 12, 16, 26))),
                GlassClearOuterBorder = Solid(116, 0, 0, 0),
                GlassClearTopRim = Solid(84, 255, 255, 255),
                GlassClearLeftRim = Solid(42, 186, 230, 253),
                GlassClearBottomRim = Solid(22, 255, 255, 255),

                // Exact .glass-regular (165deg elevated frosted dock/card + cyan refraction left edge)
                GlassRegularBg = Grad(new Point(0, 0), new Point(0.18, 1),
                    Tuple.Create(0.0, Color.FromArgb(218, 24, 29, 42)),
                    Tuple.Create(1.0, Color.FromArgb(204, 14, 18, 28))),
                GlassRegularOuterBorder = Solid(128, 0, 0, 0),
                GlassRegularTopRim = Solid(92, 255, 255, 255),
                GlassRegularLeftRim = Solid(38, 186, 230, 253),
                GlassRegularBottomRim = Solid(24, 255, 255, 255),

                LensingInnerColor = Color.FromArgb(42, 255, 255, 255),
                LensingMidColor = Color.FromArgb(10, 186, 230, 253),

                SubCardBg = Solid(15, 255, 255, 255),
                SubCardBorder = Solid(20, 255, 255, 255),
                Hairline = Solid(22, 255, 255, 255),

                TextPrimary = Solid(246, 248, 250, 252),
                TextSecondary = Solid(204, 226, 232, 240),
                TextMuted = Solid(176, 203, 213, 225),
                TextFaint = Solid(152, 164, 179, 198),

                AccentBrush = Solid(56, 189, 248),
                AccentGrad = Grad(new Point(0, 0), new Point(1, 1),
                    Tuple.Create(0.0, Color.FromRgb(56, 189, 248)),
                    Tuple.Create(1.0, Color.FromRgb(37, 99, 235))),
                AccentGradHover = Grad(new Point(0, 0), new Point(1, 1),
                    Tuple.Create(0.0, Color.FromRgb(84, 203, 252)),
                    Tuple.Create(1.0, Color.FromRgb(52, 114, 245))),
                AccentSoftBg = Solid(26, 56, 189, 248),
                AccentSoftHoverBg = Solid(46, 56, 189, 248),
                AccentSoftBorder = Solid(72, 56, 189, 248),
                LogoGrad = Grad(new Point(0.1, 0), new Point(0.9, 1),
                    Tuple.Create(0.0, Color.FromRgb(56, 189, 248)),
                    Tuple.Create(1.0, Color.FromRgb(37, 99, 235))),
                TagBg = Solid(46, 56, 189, 248),
                TagFg = Solid(125, 211, 252),
                ChipBg = Solid(16, 255, 255, 255),
                ChipBorder = Solid(24, 255, 255, 255),
                SecondaryBtnBg = Solid(28, 255, 255, 255),
                SecondaryBtnHoverBg = Solid(46, 255, 255, 255),
                SecondaryBtnBorder = Solid(32, 255, 255, 255),
                IconHoverBg = Solid(36, 255, 255, 255),
                DangerBrush = Solid(244, 63, 94),
                DangerSoftBg = Solid(38, 244, 63, 94),
                SuccessBrush = Solid(52, 211, 153),
                SuccessSoftBg = Solid(38, 52, 211, 153),
                SuccessBadgeBorder = Solid(255, 20, 25, 38),

                InputBg = Solid(74, 0, 0, 0),
                InputBorder = Solid(34, 255, 255, 255),
                InputFocusBorder = Solid(56, 189, 248),

                SwitchOffBg = Solid(52, 255, 255, 255),
                SwitchOnBg = Solid(14, 165, 233),
                ProgressTrackBg = Solid(36, 255, 255, 255),

                CardShadowColor = Color.FromRgb(0, 0, 0),
                CardShadowOpacity = 0.50,
                PillShadowColor = Color.FromRgb(0, 0, 0),
                PillShadowOpacity = 0.34
            };
        }

        private static GlassTheme BuildLight()
        {
            return new GlassTheme
            {
                IsLight = true,
                // Matches src/render/device.rs welcome screen opacity: 0.78 * 0.72 = 0.56 (alpha 152)
                CanvasBackdropLive = Solid(152, 237, 242, 250),
                CanvasBackdropSolid = Grad(new Point(0, 0), new Point(1, 1),
                    Tuple.Create(0.0, Color.FromRgb(233, 240, 251)),
                    Tuple.Create(0.52, Color.FromRgb(239, 245, 253)),
                    Tuple.Create(1.0, Color.FromRgb(226, 235, 248))),
                AmbientGlowTop = Radial(new Point(0.20, 0.14), 0.58, 0.54,
                    Color.FromArgb(62, 56, 189, 248), Color.FromArgb(0, 56, 189, 248)),
                AmbientGlowBottom = Radial(new Point(0.84, 0.88), 0.54, 0.52,
                    Color.FromArgb(44, 37, 99, 235), Color.FromArgb(0, 37, 99, 235)),
                WindowRim = Solid(26, 15, 23, 42),

                // Exact light .glass-clear (pearl liquid glass + pure white specular top bevel)
                GlassClearBg = Grad(new Point(0, 0), new Point(0.22, 1),
                    Tuple.Create(0.0, Color.FromArgb(214, 252, 253, 255)),
                    Tuple.Create(1.0, Color.FromArgb(196, 238, 243, 250))),
                GlassClearOuterBorder = Solid(30, 15, 23, 42),
                GlassClearTopRim = Solid(250, 255, 255, 255),
                GlassClearLeftRim = Solid(140, 255, 255, 255),
                GlassClearBottomRim = Solid(52, 148, 163, 184),

                // Exact light .glass-regular
                GlassRegularBg = Grad(new Point(0, 0), new Point(0.18, 1),
                    Tuple.Create(0.0, Color.FromArgb(234, 255, 255, 255)),
                    Tuple.Create(1.0, Color.FromArgb(218, 240, 245, 252))),
                GlassRegularOuterBorder = Solid(32, 15, 23, 42),
                GlassRegularTopRim = Solid(255, 255, 255, 255),
                GlassRegularLeftRim = Solid(165, 255, 255, 255),
                GlassRegularBottomRim = Solid(58, 148, 163, 184),

                LensingInnerColor = Color.FromArgb(145, 255, 255, 255),
                LensingMidColor = Color.FromArgb(32, 255, 255, 255),

                SubCardBg = Solid(11, 15, 23, 42),
                SubCardBorder = Solid(18, 15, 23, 42),
                Hairline = Solid(22, 15, 23, 42),

                TextPrimary = Solid(240, 15, 23, 42),
                TextSecondary = Solid(206, 30, 41, 59),
                TextMuted = Solid(188, 71, 85, 105),
                TextFaint = Solid(168, 92, 108, 130),

                AccentBrush = Solid(2, 132, 199),
                AccentGrad = Grad(new Point(0, 0), new Point(1, 1),
                    Tuple.Create(0.0, Color.FromRgb(56, 189, 248)),
                    Tuple.Create(1.0, Color.FromRgb(37, 99, 235))),
                AccentGradHover = Grad(new Point(0, 0), new Point(1, 1),
                    Tuple.Create(0.0, Color.FromRgb(38, 179, 246)),
                    Tuple.Create(1.0, Color.FromRgb(29, 86, 224))),
                AccentSoftBg = Solid(22, 14, 165, 233),
                AccentSoftHoverBg = Solid(38, 14, 165, 233),
                AccentSoftBorder = Solid(66, 14, 165, 233),
                LogoGrad = Grad(new Point(0.1, 0), new Point(0.9, 1),
                    Tuple.Create(0.0, Color.FromRgb(56, 189, 248)),
                    Tuple.Create(1.0, Color.FromRgb(37, 99, 235))),
                TagBg = Solid(34, 14, 165, 233),
                TagFg = Solid(2, 132, 199),
                ChipBg = Solid(14, 15, 23, 42),
                ChipBorder = Solid(22, 15, 23, 42),
                SecondaryBtnBg = Solid(20, 15, 23, 42),
                SecondaryBtnHoverBg = Solid(34, 15, 23, 42),
                SecondaryBtnBorder = Solid(26, 15, 23, 42),
                IconHoverBg = Solid(22, 15, 23, 42),
                DangerBrush = Solid(244, 63, 94),
                DangerSoftBg = Solid(28, 244, 63, 94),
                SuccessBrush = Solid(5, 150, 105),
                SuccessSoftBg = Solid(30, 16, 185, 129),
                SuccessBadgeBorder = Solid(255, 255, 255, 255),

                InputBg = Solid(224, 255, 255, 255),
                InputBorder = Solid(32, 15, 23, 42),
                InputFocusBorder = Solid(2, 132, 199),

                SwitchOffBg = Solid(42, 15, 23, 42),
                SwitchOnBg = Solid(14, 165, 233),
                ProgressTrackBg = Solid(26, 15, 23, 42),

                CardShadowColor = Color.FromRgb(15, 23, 42),
                CardShadowOpacity = 0.17,
                PillShadowColor = Color.FromRgb(15, 23, 42),
                PillShadowOpacity = 0.12
            };
        }

        public static DropShadowEffect Shadow(Color color, double opacity, double blur, double depth)
        {
            return new DropShadowEffect
            {
                Color = color,
                Opacity = opacity,
                BlurRadius = blur,
                ShadowDepth = depth,
                Direction = 270,
                RenderingBias = RenderingBias.Quality
            };
        }
    }

    /// <summary>Multi-layer Apple Liquid Glass surface (outer hairline + directional bevels + cursor-tracked lensing).</summary>
    internal sealed class GlassSurface
    {
        public readonly Border Shell;
        public readonly Border TopRim;
        public readonly Border LeftRim;
        public readonly Border BottomRim;
        public readonly Border Lensing;
        public readonly Grid ContentHost;
        private readonly bool regular;
        private readonly double radius;
        private readonly RadialGradientBrush lensingBrush;
        private bool hovered;

        public GlassSurface(bool isRegular, double cornerRadius, Thickness padding)
        {
            regular = isRegular;
            radius = cornerRadius;

            Shell = new Border
            {
                CornerRadius = new CornerRadius(cornerRadius),
                BorderThickness = new Thickness(0.9),
                SnapsToDevicePixels = true
            };

            var stack = new Grid();
            double innerRadius = Math.Max(0, cornerRadius - 0.8);

            // Directional inner bevels matching ui/index.html inset box-shadows
            TopRim = new Border { CornerRadius = new CornerRadius(innerRadius), BorderThickness = new Thickness(0, 0.9, 0, 0), IsHitTestVisible = false };
            LeftRim = new Border { CornerRadius = new CornerRadius(innerRadius), BorderThickness = new Thickness(0.85, 0, 0, 0), IsHitTestVisible = false };
            BottomRim = new Border { CornerRadius = new CornerRadius(innerRadius), BorderThickness = new Thickness(0, 0, 0, 0.8), IsHitTestVisible = false };

            lensingBrush = new RadialGradientBrush
            {
                MappingMode = BrushMappingMode.RelativeToBoundingBox,
                Center = new Point(0.5, 0.5),
                GradientOrigin = new Point(0.5, 0.5),
                RadiusX = 0.45,
                RadiusY = 0.55
            };
            lensingBrush.GradientStops.Add(new GradientStop(Colors.Transparent, 0));
            lensingBrush.GradientStops.Add(new GradientStop(Colors.Transparent, 0.48));
            lensingBrush.GradientStops.Add(new GradientStop(Colors.Transparent, 1.0));

            Lensing = new Border
            {
                CornerRadius = new CornerRadius(innerRadius),
                Background = lensingBrush,
                Opacity = 0,
                IsHitTestVisible = false
            };

            ContentHost = new Grid { Margin = padding };

            stack.Children.Add(Lensing);
            stack.Children.Add(TopRim);
            stack.Children.Add(LeftRim);
            stack.Children.Add(BottomRim);
            stack.Children.Add(ContentHost);
            Shell.Child = stack;

            Shell.MouseMove += OnMouseMove;
            Shell.MouseLeave += OnMouseLeave;
        }

        public UIElement Child
        {
            get { return ContentHost.Children.Count > 0 ? ContentHost.Children[0] : null; }
            set { ContentHost.Children.Clear(); if (value != null) ContentHost.Children.Add(value); }
        }

        public void ApplyTheme(GlassTheme t)
        {
            Shell.Background = regular ? t.GlassRegularBg : t.GlassClearBg;
            Shell.BorderBrush = regular ? t.GlassRegularOuterBorder : t.GlassClearOuterBorder;
            Shell.Effect = regular
                ? GlassTheme.Shadow(t.CardShadowColor, t.CardShadowOpacity, 44, 14)
                : GlassTheme.Shadow(t.PillShadowColor, t.PillShadowOpacity, 18, 5);
            TopRim.BorderBrush = regular ? t.GlassRegularTopRim : t.GlassClearTopRim;
            LeftRim.BorderBrush = regular ? t.GlassRegularLeftRim : t.GlassClearLeftRim;
            BottomRim.BorderBrush = regular ? t.GlassRegularBottomRim : t.GlassClearBottomRim;

            lensingBrush.GradientStops[0].Color = t.LensingInnerColor;
            lensingBrush.GradientStops[1].Color = t.LensingMidColor;
            lensingBrush.GradientStops[2].Color = Color.FromArgb(0, t.LensingMidColor.R, t.LensingMidColor.G, t.LensingMidColor.B);
        }

        private void OnMouseMove(object sender, MouseEventArgs e)
        {
            double w = Shell.ActualWidth, h = Shell.ActualHeight;
            if (w <= 1 || h <= 1) return;
            var pos = e.GetPosition(Shell);
            var rel = new Point(Math.Max(0, Math.Min(1, pos.X / w)), Math.Max(0, Math.Min(1, pos.Y / h)));
            lensingBrush.Center = rel;
            lensingBrush.GradientOrigin = rel;
            lensingBrush.RadiusX = Math.Min(0.85, 130.0 / w);
            lensingBrush.RadiusY = Math.Min(1.2, 130.0 / h);
            if (!hovered)
            {
                hovered = true;
                Lensing.BeginAnimation(UIElement.OpacityProperty,
                    new DoubleAnimation(1.0, TimeSpan.FromMilliseconds(160)));
            }
        }

        private void OnMouseLeave(object sender, MouseEventArgs e)
        {
            if (!hovered) return;
            hovered = false;
            Lensing.BeginAnimation(UIElement.OpacityProperty,
                new DoubleAnimation(0.0, TimeSpan.FromMilliseconds(220)));
        }
    }

    /// <summary>Win32 association queries and OS Settings launches only.</summary>
    internal static class DefaultApps
    {
        [DllImport("shlwapi.dll", CharSet = CharSet.Unicode, EntryPoint = "AssocQueryStringW")]
        private static extern int AssocQueryString(int flags, int str, string assoc, string extra, StringBuilder output, ref uint size);
        [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
        private static extern IntPtr ShellExecute(IntPtr hwnd, string op, string file, string args, string cwd, int show);

        private static readonly string[] DisplayExtensions = { ".jpg", ".jpeg", ".png", ".webp" };
        private const int Executable = 2, Friendly = 4;

        public static bool IsModernWindows { get { return NativeWindow.WindowsBuild >= 22621; } }
        public static string SettingsUri { get { return IsModernWindows ? "ms-settings:defaultapps?registeredAppUser=GlassView" : "ms-settings:defaultapps"; } }

        public static bool IsGlassView(string executable)
        {
            if (string.IsNullOrWhiteSpace(executable)) return false;
            try { return string.Equals(IOPath.GetFileName(executable.Trim().Trim('"')), "glassview.exe", StringComparison.OrdinalIgnoreCase); }
            catch { return false; }
        }

        private static string Query(string extension, int what)
        {
            uint length = 0;
            int hr = AssocQueryString(0, what, extension, null, null, ref length);
            if (hr == 0 || length == 0 || length > 32768) return "";
            var buffer = new StringBuilder((int)length + 1);
            hr = AssocQueryString(0, what, extension, null, buffer, ref length);
            return hr == 0 ? buffer.ToString().Trim() : "";
        }

        public static List<AssociationRow> ReadCurrent()
        {
            var rows = new List<AssociationRow>();
            foreach (string ext in DisplayExtensions)
            {
                string exe = Query(ext, Executable), friendly = Query(ext, Friendly);
                bool gv = IsGlassView(exe);
                rows.Add(new AssociationRow(ext, gv ? "琉璃看图" : NormalizeAppLabel(friendly, exe), gv, gv ? "matched" : "other"));
            }
            return rows;
        }

        private static string NormalizeAppLabel(string friendly, string exe)
        {
            if (string.IsNullOrWhiteSpace(friendly) || friendly == "选取应用" || friendly.Equals("Pick an app", StringComparison.OrdinalIgnoreCase)) return "尚未指定";
            if (friendly.IndexOf("照片", StringComparison.Ordinal) >= 0 || friendly.IndexOf("Photos", StringComparison.OrdinalIgnoreCase) >= 0) return "照片";
            if (friendly.IndexOf("画图", StringComparison.Ordinal) >= 0 || friendly.IndexOf("Paint", StringComparison.OrdinalIgnoreCase) >= 0) return "画图";
            try
            {
                if (string.Equals(IOPath.GetFileName(exe.Trim().Trim('"')), "OpenWith.exe", StringComparison.OrdinalIgnoreCase)) return "尚未指定";
            }
            catch { }
            return friendly.Length > 12 ? friendly.Substring(0, 11) + "…" : friendly;
        }

        public static bool OpenSettings()
        {
            try { return ShellExecute(IntPtr.Zero, "open", SettingsUri, null, null, 1).ToInt64() > 32; }
            catch { return false; }
        }

        public static void Launch(string path, string fileArg)
        {
            if (string.IsNullOrWhiteSpace(path) || !File.Exists(path)) throw new FileNotFoundException("找不到程序", path);
            var psi = new ProcessStartInfo(path)
            {
                UseShellExecute = true,
                WorkingDirectory = IOPath.GetDirectoryName(path)
            };
            if (!string.IsNullOrWhiteSpace(fileArg))
                psi.Arguments = "\"" + fileArg.Replace("\"", "\\\"") + "\"";
            Process.Start(psi);
        }
    }

    internal sealed class InstallerShell : IDisposable
    {
        // Exact match with GlassView main window initial size (src/app/window.rs: 960 x 640)
        private const double DesignW = 960, DesignH = 640;

        private readonly UiOptions o;
        private readonly UiModel m;
        private readonly Window window;
        private readonly Grid rootStage;
        private readonly Border windowBackdrop, glowTopLayer, glowBottomLayer, windowRim;

        // Top floating chrome (12px concentric inset, 36px height — exact mirror of ui/index.html)
        private readonly GlassSurface metaPillSurface, winCapsuleSurface;
        private readonly Border metaVersionTag, winSep;
        private readonly TextBlock metaName, metaVersionText, metaSubtitle;
        private readonly Ellipse metaSepDot;
        private readonly Border btnTheme, btnMin, btnClose;
        private readonly Viewbox themeIconHost;
        private readonly ShapePath minGlyph, closeGlyph;

        // Center floating Liquid Glass card (.glass-regular, CornerRadius=24)
        private readonly GlassSurface mainCardSurface;
        private readonly StackPanel welcomeView, installingView, completedView, failedView;

        // Welcome view controls
        private readonly StackPanel welcomeCompactHeader;
        private readonly Grid welcomeExpandedHeader;
        private readonly Border welcomeLogoCompact, welcomeLogoExpanded;
        private readonly TextBlock welcomeTitleCompact, welcomeSubCompact, welcomeTitleExpanded, welcomeSubExpanded;
        private readonly StackPanel upgradeJumpRow;
        private readonly Border upgradeJumpPill, upgradeChannelBadge, upgradeChecklistCard, newerWarnCard;
        private readonly TextBlock upgradeJumpText, upgradeChannelText, upgradeCheck1Text, upgradeCheck2Text, newerWarnText;
        private readonly ShapePath upgradeCheck1Icon, upgradeCheck2Icon;
        private readonly WrapPanel featureChips;
        private readonly List<ShapePath> chipIcons = new List<ShapePath>();
        private readonly Border welcomeSummaryCard;
        private readonly ShapePath summaryFolderIcon, customToggleChevron, collapseChevron, browseFolderIcon;
        private readonly TextBlock summaryPathLabel, summaryPathValue, toggleCustomLinkText;
        private readonly Border toggleCustomLink;
        private readonly StackPanel customOptionsPanel;
        private readonly Border pathCard, pathInputShell, browseBtn, optionsCard, openWithBadge;
        private readonly TextBlock pathSectionLabel, pathHintText, optionsSectionLabel, browseBtnText, openWithBadgeText;
        private readonly TextBox pathEdit;
        private readonly CheckBox desktopSwitch, contextSwitch, openWithSwitch;
        private readonly TextBlock desktopLabel, contextLabel, openWithLabel, welcomeFootnote;
        private readonly Border welcomeActionRow, collapseCustomBtn, welcomePrimaryBtn;
        private readonly TextBlock collapseCustomText, welcomePrimaryText;
        private readonly ShapePath welcomePrimaryArrow;

        // Installing view controls
        private readonly Border installLogo, progressCard, progressTrack, progressFill, progressShimmer, cancelBtn;
        private readonly TranslateTransform shimmerShift;
        private readonly TextBlock installTitle, installSub, progressStageLabel, progressPctLabel, progressPathLabel, cancelBtnText;

        // Completed view controls
        private readonly Border completeLogo, completeBadge, assocCard, assocOpenBtn, assocCountBadge;
        private readonly Grid assocCollapsedRow;
        private readonly StackPanel assocExpandedPanel;
        private readonly TextBlock completeTitle, completeSub, assocCollapsedTitle, assocCollapsedSub, assocOpenBtnText;
        private readonly TextBlock assocHeaderTitle, assocCountText, assocReopenText, assocNote, assocGuidance;
        private readonly Border assocRefreshBtn, assocReopenBtn, assocCloseBtn, laterBtn, launchBtn;
        private readonly ShapePath assocOpenArrow, assocReopenArrow, assocRefreshGlyph, assocCloseGlyph, launchArrow;
        private readonly StackPanel assocRows;
        private readonly TextBlock laterBtnText, launchBtnText;

        // Failed view controls
        private readonly Border failBadge, failCloseBtn, failRetryBtn;
        private readonly TextBlock failTitle, failMessage, failCloseText, failRetryText;

        // Bottom floating step indicator pill (echoes GlassView bottom dock)
        private readonly GlassSurface stepPillSurface;
        private readonly Border[] stepDotHosts = new Border[3];
        private readonly Ellipse[] stepDots = new Ellipse[3];
        private readonly ShapePath[] stepChecks = new ShapePath[3];
        private readonly TextBlock[] stepLabels = new TextBlock[3];
        private readonly ShapePath[] stepSeps = new ShapePath[2];

        private readonly DispatcherTimer timer;
        private bool liveBackdropActive;
        private bool writing;
        private double displayedProgress;
        private double shimmerPhase;
        private bool associationsAwaitingReturn;
        private bool associationsSawOtherFocus;
        private DateTime associationsUntilUtc;
        private bool pathFocused;
        private string lastVisualKey = "";

        public Window OwnerWindow { get { return window; } }

        public InstallerShell(UiOptions options, UiModel model)
        {
            o = options;
            m = model;
            if (!m.Preview) m.LightTheme = NativeWindow.IsWindowsLightTheme();
            if (!m.Preview && string.IsNullOrWhiteSpace(m.InstallPath)) m.InstallPath = DefaultInstallPath();
            if (!m.Preview && string.IsNullOrWhiteSpace(m.InstallPathDisplay)) m.InstallPathDisplay = FormatDisplayPath(m.InstallPath);

            var work = SystemParameters.WorkArea;
            double targetW = m.PassiveUpdate ? 432 : DesignW;
            double targetH = m.PassiveUpdate ? 264 : DesignH;
            double winW = m.Preview ? targetW : Math.Min(targetW, Math.Max(400, Math.Round(work.Width - 48)));
            double winH = m.Preview ? targetH : Math.Min(targetH, Math.Max(236, Math.Round(work.Height - 48)));

            rootStage = new Grid { Width = winW, Height = winH, ClipToBounds = true };

            // Layer 0: Translucent Liquid Glass canvas + subtle chromatic caustics + 1px architectural rim
            windowBackdrop = new Border { IsHitTestVisible = false };
            glowTopLayer = new Border { IsHitTestVisible = false };
            glowBottomLayer = new Border { IsHitTestVisible = false };
            windowRim = new Border { BorderThickness = new Thickness(1), IsHitTestVisible = false };
            rootStage.Children.Add(windowBackdrop);
            rootStage.Children.Add(glowTopLayer);
            rootStage.Children.Add(glowBottomLayer);

            // Drag surface behind floating chrome so dragging empty canvas moves the window cleanly
            var dragSurface = new Border { Background = Brushes.Transparent };
            dragSurface.MouseLeftButtonDown += OnDragWindow;
            rootStage.Children.Add(dragSurface);

            // Layout grid: top bar (56px), center stage (*), bottom dock pill (52px)
            var layout = new Grid();
            layout.RowDefinitions.Add(new RowDefinition { Height = new GridLength(m.PassiveUpdate ? 0 : 56) });
            layout.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, GridUnitType.Star) });
            layout.RowDefinitions.Add(new RowDefinition { Height = new GridLength(m.PassiveUpdate ? 0 : 52) });
            rootStage.Children.Add(layout);

            // ---- Top Floating Header Bar (12px inset, 36px height) ----
            var topBar = new DockPanel { Margin = new Thickness(12, 12, 12, 0), VerticalAlignment = VerticalAlignment.Top, LastChildFill = false };
            metaPillSurface = new GlassSurface(false, 18, new Thickness(14, 0, 14, 0));
            metaPillSurface.Shell.Height = 36;
            metaPillSurface.Shell.MouseLeftButtonDown += OnDragWindow;
            metaPillSurface.Shell.Cursor = Cursors.Hand;
            var metaRow = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center };
            metaName = Text("琉璃看图", 13, FontWeights.SemiBold);
            metaVersionText = Text("v" + m.Version, 10.5, FontWeights.SemiBold);
            metaVersionTag = new Border
            {
                Height = 19,
                CornerRadius = new CornerRadius(9.5),
                Padding = new Thickness(7, 0, 7, 0),
                Margin = new Thickness(8, 0, 0, 0),
                VerticalAlignment = VerticalAlignment.Center,
                Child = metaVersionText
            };
            metaSepDot = new Ellipse { Width = 3, Height = 3, Margin = new Thickness(8, 0, 8, 0), VerticalAlignment = VerticalAlignment.Center };
            metaSubtitle = Text("安装向导", 11.5, FontWeights.Normal);
            metaRow.Children.Add(metaName);
            metaRow.Children.Add(metaVersionTag);
            metaRow.Children.Add(metaSepDot);
            metaRow.Children.Add(metaSubtitle);
            metaPillSurface.Child = metaRow;
            DockPanel.SetDock(metaPillSurface.Shell, Dock.Left);
            topBar.Children.Add(metaPillSurface.Shell);

            winCapsuleSurface = new GlassSurface(false, 18, new Thickness(4, 0, 4, 0));
            winCapsuleSurface.Shell.Height = 36;
            var winRow = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center };
            themeIconHost = new Viewbox { Width = 16, Height = 16, IsHitTestVisible = false };
            btnTheme = MakeIconBtn(themeIconHost, ToggleTheme, "切换深浅琉璃主题", false);
            winSep = new Border { Width = 1, Height = 14, Margin = new Thickness(3, 0, 3, 0), VerticalAlignment = VerticalAlignment.Center };
            minGlyph = SfGlyph("M 5,10 L 15,10", 1.6);
            btnMin = MakeIconBtn(WrapIcon(minGlyph, 15), Minimize, "最小化", false);
            closeGlyph = SfGlyph("M 5.5,5.5 L 14.5,14.5 M 14.5,5.5 L 5.5,14.5", 1.6);
            btnClose = MakeIconBtn(WrapIcon(closeGlyph, 15), RequestClose, "关闭 (Esc)", true);
            winRow.Children.Add(btnTheme);
            winRow.Children.Add(winSep);
            winRow.Children.Add(btnMin);
            winRow.Children.Add(btnClose);
            winCapsuleSurface.Child = winRow;
            DockPanel.SetDock(winCapsuleSurface.Shell, Dock.Right);
            topBar.Children.Add(winCapsuleSurface.Shell);
            Grid.SetRow(topBar, 0);
            if (m.PassiveUpdate) topBar.Visibility = Visibility.Collapsed;
            layout.Children.Add(topBar);

            // ---- Center Stage: Floating .glass-regular Card (single unified surface in passive mode) ----
            var cardContainer = new Grid
            {
                HorizontalAlignment = m.PassiveUpdate ? HorizontalAlignment.Stretch : HorizontalAlignment.Center,
                VerticalAlignment = VerticalAlignment.Center
            };
            mainCardSurface = new GlassSurface(true, m.PassiveUpdate ? 0 : 24, m.PassiveUpdate ? new Thickness(28, 22, 28, 22) : new Thickness(26, 24, 26, 24));
            if (m.PassiveUpdate)
            {
                mainCardSurface.Shell.Width = double.NaN;
                mainCardSurface.Shell.HorizontalAlignment = HorizontalAlignment.Stretch;
                mainCardSurface.Shell.BorderThickness = new Thickness(0);
                mainCardSurface.Shell.MouseLeftButtonDown += OnDragWindow;
                mainCardSurface.TopRim.Visibility = Visibility.Collapsed;
                mainCardSurface.LeftRim.Visibility = Visibility.Collapsed;
                mainCardSurface.BottomRim.Visibility = Visibility.Collapsed;
                mainCardSurface.Lensing.Visibility = Visibility.Collapsed;
            }
            else
            {
                mainCardSurface.Shell.Width = 424;
            }

            var cardBody = new Grid();
            mainCardSurface.Child = cardBody;
            cardContainer.Children.Add(mainCardSurface.Shell);
            Grid.SetRow(cardContainer, 1);
            layout.Children.Add(cardContainer);

            // Build all 4 views inside cardBody
            welcomeView = BuildWelcomeView(
                out welcomeCompactHeader, out welcomeExpandedHeader,
                out welcomeLogoCompact, out welcomeLogoExpanded,
                out welcomeTitleCompact, out welcomeSubCompact,
                out welcomeTitleExpanded, out welcomeSubExpanded,
                out upgradeJumpRow, out upgradeJumpPill, out upgradeJumpText, out upgradeChannelBadge, out upgradeChannelText,
                out upgradeChecklistCard, out upgradeCheck1Icon, out upgradeCheck1Text, out upgradeCheck2Icon, out upgradeCheck2Text,
                out newerWarnCard, out newerWarnText,
                out featureChips, out welcomeSummaryCard, out summaryFolderIcon,
                out summaryPathLabel, out summaryPathValue, out toggleCustomLink, out toggleCustomLinkText, out customToggleChevron,
                out customOptionsPanel, out pathCard, out pathSectionLabel, out pathInputShell, out pathEdit,
                out browseBtn, out browseFolderIcon, out browseBtnText, out pathHintText,
                out optionsCard, out optionsSectionLabel,
                out desktopSwitch, out desktopLabel,
                out contextSwitch, out contextLabel,
                out openWithSwitch, out openWithLabel, out openWithBadge, out openWithBadgeText,
                out welcomeActionRow, out collapseCustomBtn, out collapseChevron, out collapseCustomText,
                out welcomePrimaryBtn, out welcomePrimaryText, out welcomePrimaryArrow,
                out welcomeFootnote);
            cardBody.Children.Add(welcomeView);

            installingView = BuildInstallingView(
                out installLogo, out installTitle, out installSub,
                out progressCard, out progressStageLabel, out progressPctLabel,
                out progressTrack, out progressFill, out progressShimmer, out shimmerShift, out progressPathLabel,
                out cancelBtn, out cancelBtnText);
            cardBody.Children.Add(installingView);

            completedView = BuildCompletedView(
                out completeLogo, out completeBadge, out completeTitle, out completeSub,
                out assocCard, out assocCollapsedRow, out assocCollapsedTitle, out assocCollapsedSub,
                out assocOpenBtn, out assocOpenBtnText, out assocOpenArrow,
                out assocExpandedPanel, out assocHeaderTitle, out assocCountBadge, out assocCountText,
                out assocRefreshBtn, out assocRefreshGlyph, out assocReopenBtn, out assocReopenText, out assocReopenArrow,
                out assocCloseBtn, out assocCloseGlyph, out assocRows, out assocNote, out assocGuidance,
                out laterBtn, out laterBtnText, out launchBtn, out launchBtnText, out launchArrow);
            cardBody.Children.Add(completedView);

            failedView = BuildFailedView(
                out failBadge, out failTitle, out failMessage,
                out failCloseBtn, out failCloseText, out failRetryBtn, out failRetryText);
            cardBody.Children.Add(failedView);

            // ---- Bottom Floating Step Indicator Pill (mirrors bottom dock) ----
            stepPillSurface = new GlassSurface(false, 16, new Thickness(14, 0, 14, 0));
            stepPillSurface.Shell.Height = 32;
            stepPillSurface.Shell.HorizontalAlignment = HorizontalAlignment.Center;
            stepPillSurface.Shell.VerticalAlignment = VerticalAlignment.Bottom;
            stepPillSurface.Shell.Margin = new Thickness(0, 0, 0, 14);
            var stepRow = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center };
            string[] names = { "准备安装", "安装组件", "完成设置" };
            for (int i = 0; i < 3; i++)
            {
                if (i > 0)
                {
                    stepSeps[i - 1] = SfGlyph("M 8,6 L 12,10 L 8,14", 1.55);
                    var sepBox = WrapIcon(stepSeps[i - 1], 12);
                    sepBox.Margin = new Thickness(8, 0, 8, 0);
                    stepRow.Children.Add(sepBox);
                }
                stepDots[i] = new Ellipse { Width = 6, Height = 6, HorizontalAlignment = HorizontalAlignment.Center, VerticalAlignment = VerticalAlignment.Center };
                stepChecks[i] = SfGlyph("M 5,10.5 L 8.5,14 L 15,6.5", 2.1);
                var checkBox = WrapIcon(stepChecks[i], 11);
                checkBox.Visibility = Visibility.Collapsed;
                var dotStack = new Grid();
                dotStack.Children.Add(stepDots[i]);
                dotStack.Children.Add(checkBox);
                stepDotHosts[i] = new Border { Width = 12, Height = 12, Margin = new Thickness(0, 0, 5, 0), VerticalAlignment = VerticalAlignment.Center, Child = dotStack, Tag = checkBox };
                stepLabels[i] = Text(names[i], 11.5, FontWeights.Medium);
                stepRow.Children.Add(stepDotHosts[i]);
                stepRow.Children.Add(stepLabels[i]);
            }
            stepPillSurface.Child = stepRow;
            if (m.PassiveUpdate) stepPillSurface.Shell.Visibility = Visibility.Collapsed;
            Grid.SetRow(stepPillSurface.Shell, 2);
            layout.Children.Add(stepPillSurface.Shell);

            rootStage.Children.Add(windowRim);

            window = new Window
            {
                Title = m.PassiveUpdate ? "正在更新琉璃看图" : "琉璃看图 — 安装",
                Width = winW,
                Height = winH,
                MinWidth = m.PassiveUpdate ? 400 : 640,
                MinHeight = m.PassiveUpdate ? 236 : 480,
                WindowStyle = WindowStyle.None,
                ResizeMode = m.PassiveUpdate ? ResizeMode.NoResize : ResizeMode.CanMinimize,
                AllowsTransparency = false,
                Background = Brushes.Transparent,
                ShowInTaskbar = true,
                WindowStartupLocation = WindowStartupLocation.CenterScreen,
                UseLayoutRounding = true,
                SnapsToDevicePixels = true,
                Content = rootStage
            };
            window.SetValue(TextOptions.TextFormattingModeProperty, TextFormattingMode.Display);
            window.SetValue(TextOptions.TextRenderingModeProperty, TextRenderingMode.ClearType);

            window.SourceInitialized += OnSourceInitialized;
            window.Loaded += (s, e) => OnLoaded();
            window.Closing += OnClosing;
            window.PreviewKeyDown += OnKeyDown;
            window.Activated += (s, e) => { if (!m.Preview) RefreshAfterReturn(); };

            timer = new DispatcherTimer(DispatcherPriority.Render) { Interval = TimeSpan.FromMilliseconds(16) };
            timer.Tick += (s, e) => Tick();
            m.PropertyChanged += (s, e) => Sync(e.PropertyName);

            ApplyTheme();
            Sync(null);
        }

        private static string DefaultInstallPath()
        {
            return IOPath.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Programs", "GlassView");
        }

        private static string FormatDisplayPath(string fullPath)
        {
            if (string.IsNullOrWhiteSpace(fullPath)) return "";
            string localApp = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
            if (!string.IsNullOrEmpty(localApp) && fullPath.StartsWith(localApp, StringComparison.OrdinalIgnoreCase))
            {
                string rest = fullPath.Substring(localApp.Length);
                if (rest.Length == 0 || rest[0] == '\\') return "%LOCALAPPDATA%" + rest;
            }
            return fullPath;
        }

        // ---- UI Builders (100% vector, matching ui/index.html) --------------

        private StackPanel BuildWelcomeView(
            out StackPanel compactHeader, out Grid expandedHeader,
            out Border logoCompact, out Border logoExpanded,
            out TextBlock titleCompact, out TextBlock subCompact,
            out TextBlock titleExpanded, out TextBlock subExpanded,
            out StackPanel jumpRow, out Border jumpPill, out TextBlock jumpText, out Border chanBadge, out TextBlock chanText,
            out Border checkCard, out ShapePath chk1Icon, out TextBlock chk1Text, out ShapePath chk2Icon, out TextBlock chk2Text,
            out Border warnCard, out TextBlock warnText,
            out WrapPanel chips, out Border summaryCard, out ShapePath sumFolderIcon,
            out TextBlock sumLabel, out TextBlock sumPath, out Border customToggle, out TextBlock customToggleText, out ShapePath customChevron,
            out StackPanel optionsStack, out Border pCard, out TextBlock pSecLabel, out Border pShell, out TextBox pEdit,
            out Border bBtn, out ShapePath bFolderIcon, out TextBlock bBtnText, out TextBlock pHint,
            out Border oCard, out TextBlock oSecLabel,
            out CheckBox deskSw, out TextBlock deskLbl,
            out CheckBox ctxSw, out TextBlock ctxLbl,
            out CheckBox owSw, out TextBlock owLbl, out Border owBadge, out TextBlock owBadgeTxt,
            out Border actionRow, out Border collapseBtn, out ShapePath colChevron, out TextBlock collapseTxt,
            out Border primBtn, out TextBlock primTxt, out ShapePath primArrow,
            out TextBlock foot)
        {
            var stack = new StackPanel();

            // Compact header (mirrors .welcome-card in ui/index.html)
            compactHeader = new StackPanel { HorizontalAlignment = HorizontalAlignment.Center };
            logoCompact = MakeLogoTile(54, 15, 28);
            logoCompact.Margin = new Thickness(0, 0, 0, 14);
            titleCompact = Text("琉璃看图", 20, FontWeights.SemiBold);
            titleCompact.HorizontalAlignment = HorizontalAlignment.Center;
            titleCompact.Margin = new Thickness(0, 0, 0, 6);

            // Smart upgrade version-transition pill (`v0.3.1 → v0.4.0` + edition badge)
            jumpRow = new StackPanel
            {
                Orientation = Orientation.Horizontal,
                HorizontalAlignment = HorizontalAlignment.Center,
                Margin = new Thickness(0, 0, 0, 8),
                Visibility = Visibility.Collapsed
            };
            jumpText = Text("v0.0.0 → v0.0.0", 11.5, FontWeights.SemiBold);
            jumpPill = new Border
            {
                Height = 22,
                CornerRadius = new CornerRadius(11),
                Padding = new Thickness(10, 0, 10, 0),
                BorderThickness = new Thickness(1),
                VerticalAlignment = VerticalAlignment.Center,
                Child = jumpText
            };
            chanText = Text("稳定版", 10.5, FontWeights.SemiBold);
            chanBadge = new Border
            {
                Height = 22,
                CornerRadius = new CornerRadius(11),
                Padding = new Thickness(8, 0, 8, 0),
                Margin = new Thickness(6, 0, 0, 0),
                VerticalAlignment = VerticalAlignment.Center,
                Child = chanText
            };
            jumpRow.Children.Add(jumpPill);
            jumpRow.Children.Add(chanBadge);

            subCompact = Text("液态玻璃质感 · 极速看图与矢量化标注编辑", 12.5, FontWeights.Normal);
            subCompact.HorizontalAlignment = HorizontalAlignment.Center;
            subCompact.TextAlignment = TextAlignment.Center;
            subCompact.TextWrapping = TextWrapping.Wrap;
            subCompact.Margin = new Thickness(0, 0, 0, 14);

            chips = new WrapPanel { HorizontalAlignment = HorizontalAlignment.Center, Margin = new Thickness(0, 0, 0, 18) };
            chips.Children.Add(MakeFeatureChip("全格式秒开", "M 11,3.2 L 5.2,11 L 9.8,11 L 8.8,16.8 L 14.8,9 L 10.2,9 Z"));
            chips.Children.Add(MakeFeatureChip("实时磨砂通透", "M 10,4 L 16.2,7.4 L 10,10.8 L 3.8,7.4 Z M 4.2,11.2 L 10,14.4 L 15.8,11.2"));
            chips.Children.Add(MakeFeatureChip("无损标注拼图", "M 13.8,4.2 L 15.8,6.2 L 7.6,14.4 L 4.5,15.5 L 5.6,12.4 Z"));

            compactHeader.Children.Add(logoCompact);
            compactHeader.Children.Add(titleCompact);
            compactHeader.Children.Add(jumpRow);
            compactHeader.Children.Add(subCompact);
            compactHeader.Children.Add(chips);
            stack.Children.Add(compactHeader);

            // Expanded compact-horizontal header so custom options fit comfortably in 640px height
            expandedHeader = new Grid { Margin = new Thickness(0, 0, 0, 14) };
            expandedHeader.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            expandedHeader.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            logoExpanded = MakeLogoTile(42, 12, 22);
            logoExpanded.Margin = new Thickness(0, 0, 12, 0);
            var expText = new StackPanel { VerticalAlignment = VerticalAlignment.Center };
            titleExpanded = Text("自定义安装", 16.5, FontWeights.SemiBold);
            subExpanded = Text("调整安装位置与 Windows 系统集成选项", 11.5, FontWeights.Normal);
            subExpanded.Margin = new Thickness(0, 2, 0, 0);
            expText.Children.Add(titleExpanded);
            expText.Children.Add(subExpanded);
            Grid.SetColumn(logoExpanded, 0);
            Grid.SetColumn(expText, 1);
            expandedHeader.Children.Add(logoExpanded);
            expandedHeader.Children.Add(expText);
            stack.Children.Add(expandedHeader);

            // Collapsed path summary card (.s-card)
            summaryCard = new Border { CornerRadius = new CornerRadius(14), BorderThickness = new Thickness(1), Padding = new Thickness(13, 11, 11, 11), Margin = new Thickness(0, 0, 0, 18) };
            var sumGrid = new Grid();
            sumGrid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            sumGrid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            sumGrid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });

            sumFolderIcon = SfGlyph("M 3.5,6.4 A 1.6,1.6 0 0,1 5.1,4.8 L 8.2,4.8 L 9.7,6.5 L 14.9,6.5 A 1.6,1.6 0 0,1 16.5,8.1 L 16.5,13.9 A 1.6,1.6 0 0,1 14.9,15.5 L 5.1,15.5 A 1.6,1.6 0 0,1 3.5,13.9 Z", 1.55);
            var sumIconBox = WrapIcon(sumFolderIcon, 16);
            sumIconBox.VerticalAlignment = VerticalAlignment.Center;
            sumIconBox.Margin = new Thickness(0, 0, 10, 0);

            var sumLeft = new StackPanel { Margin = new Thickness(0, 0, 10, 0), VerticalAlignment = VerticalAlignment.Center };
            sumLabel = Text("安装位置", 10.5, FontWeights.SemiBold);
            sumPath = Text(m.InstallPathDisplay, 11.5, FontWeights.Normal);
            sumPath.FontFamily = GlassTheme.MonoFont;
            sumPath.TextTrimming = TextTrimming.CharacterEllipsis;
            sumPath.Margin = new Thickness(0, 2, 0, 0);
            sumLeft.Children.Add(sumLabel);
            sumLeft.Children.Add(sumPath);

            customChevron = SfGlyph("M 5.5,8 L 10,12.5 L 14.5,8", 1.65);
            customToggle = MakeAccentSoftPill("自定义", customChevron, false, ToggleCard, "自定义安装", out customToggleText);
            customToggle.VerticalAlignment = VerticalAlignment.Center;
            Grid.SetColumn(sumIconBox, 0);
            Grid.SetColumn(sumLeft, 1);
            Grid.SetColumn(customToggle, 2);
            sumGrid.Children.Add(sumIconBox);
            sumGrid.Children.Add(sumLeft);
            sumGrid.Children.Add(customToggle);
            summaryCard.Child = sumGrid;
            stack.Children.Add(summaryCard);

            // Upgrade assurance checklist card (shown only in Upgrade mode when collapsed)
            checkCard = new Border
            {
                CornerRadius = new CornerRadius(14),
                BorderThickness = new Thickness(1),
                Padding = new Thickness(13, 10, 13, 10),
                Margin = new Thickness(0, -8, 0, 16),
                Visibility = Visibility.Collapsed
            };
            var chkStack = new StackPanel();
            chk1Icon = SfGlyph("M 5,10.5 L 8.5,14 L 15,6.5", 2.0);
            chk1Text = Text("保留现有外观、导出与快捷键配置", 11.5, FontWeights.Normal);
            var row1 = new StackPanel { Orientation = Orientation.Horizontal, Margin = new Thickness(0, 0, 0, 6) };
            var ic1 = WrapIcon(chk1Icon, 13); ic1.Margin = new Thickness(0, 0, 7, 0);
            row1.Children.Add(ic1); row1.Children.Add(chk1Text);
            chk2Icon = SfGlyph("M 5,10.5 L 8.5,14 L 15,6.5", 2.0);
            chk2Text = Text("写入前安全检测文件占用，避免中途损坏", 11.5, FontWeights.Normal);
            var row2 = new StackPanel { Orientation = Orientation.Horizontal };
            var ic2 = WrapIcon(chk2Icon, 13); ic2.Margin = new Thickness(0, 0, 7, 0);
            row2.Children.Add(ic2); row2.Children.Add(chk2Text);
            chkStack.Children.Add(row1);
            chkStack.Children.Add(row2);
            checkCard.Child = chkStack;
            stack.Children.Add(checkCard);

            // Newer-installed downgrade guard card
            warnCard = new Border
            {
                CornerRadius = new CornerRadius(14),
                BorderThickness = new Thickness(1),
                Padding = new Thickness(13, 10, 13, 10),
                Margin = new Thickness(0, -8, 0, 16),
                Visibility = Visibility.Collapsed
            };
            warnText = Text("本机已安装更高版本。如需降级，请先在 Windows 设置中卸载现有版本。", 11.5, FontWeights.Medium);
            warnText.TextWrapping = TextWrapping.Wrap;
            warnText.LineHeight = 18;
            warnCard.Child = warnText;
            stack.Children.Add(warnCard);

            // Expanded custom options (.s-card stack matching ui/index.html Settings popover)
            optionsStack = new StackPanel { Margin = new Thickness(0, 0, 0, 16) };

            pCard = new Border { CornerRadius = new CornerRadius(14), BorderThickness = new Thickness(1), Padding = new Thickness(13, 11, 13, 11), Margin = new Thickness(0, 0, 0, 10) };
            var pStack = new StackPanel();
            pSecLabel = Text("安装位置", 10.5, FontWeights.SemiBold);
            pSecLabel.Margin = new Thickness(0, 0, 0, 7);
            var pRow = new Grid();
            pRow.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            pRow.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            pShell = new Border { Height = 32, CornerRadius = new CornerRadius(9), BorderThickness = new Thickness(1), Padding = new Thickness(10, 0, 8, 0), Margin = new Thickness(0, 0, 8, 0) };
            pEdit = new TextBox
            {
                BorderThickness = new Thickness(0),
                Background = Brushes.Transparent,
                FontFamily = GlassTheme.MonoFont,
                FontSize = 11.5,
                VerticalContentAlignment = VerticalAlignment.Center,
                Padding = new Thickness(0),
                Text = m.InstallPathDisplay,
                AcceptsReturn = false,
                HorizontalScrollBarVisibility = ScrollBarVisibility.Hidden,
                VerticalScrollBarVisibility = ScrollBarVisibility.Disabled,
                Template = TextBoxTemplate()
            };
            pEdit.GotKeyboardFocus += (s, e) => { pathFocused = true; ApplyInputFocusVisual(); };
            pEdit.LostKeyboardFocus += (s, e) => { pathFocused = false; ApplyInputFocusVisual(); };
            pEdit.KeyDown += (s, e) => { if (e.Key == Key.Enter) { CommitPath(); e.Handled = true; } };
            pShell.Child = pEdit;

            bFolderIcon = SfGlyph("M 3.5,6.4 A 1.6,1.6 0 0,1 5.1,4.8 L 8.2,4.8 L 9.7,6.5 L 14.9,6.5 A 1.6,1.6 0 0,1 16.5,8.1 L 16.5,13.9 A 1.6,1.6 0 0,1 14.9,15.5 L 5.1,15.5 A 1.6,1.6 0 0,1 3.5,13.9 Z", 1.55);
            bBtn = MakeSecondaryPillWithIcon("更改", bFolderIcon, 32, 12, BrowseFolder, "选择安装文件夹", out bBtnText);
            Grid.SetColumn(pShell, 0);
            Grid.SetColumn(bBtn, 1);
            pRow.Children.Add(pShell);
            pRow.Children.Add(bBtn);

            pHint = Text("约需 10 MB 可用空间 · 免管理员权限", 10.5, FontWeights.Normal);
            pHint.Margin = new Thickness(2, 7, 0, 0);

            pStack.Children.Add(pSecLabel);
            pStack.Children.Add(pRow);
            pStack.Children.Add(pHint);
            pCard.Child = pStack;
            optionsStack.Children.Add(pCard);

            oCard = new Border { CornerRadius = new CornerRadius(14), BorderThickness = new Thickness(1), Padding = new Thickness(13, 11, 13, 11) };
            var oStack = new StackPanel();
            oSecLabel = Text("系统集成", 10.5, FontWeights.SemiBold);
            oSecLabel.Margin = new Thickness(0, 0, 0, 9);
            oStack.Children.Add(oSecLabel);

            deskSw = MakeToggleSwitch("desktop-option", "创建桌面快捷方式", m.DesktopShortcut, false);
            deskSw.Checked += (s, e) => m.DesktopShortcut = true;
            deskSw.Unchecked += (s, e) => m.DesktopShortcut = false;
            oStack.Children.Add(MakeToggleRow("创建桌面快捷方式", deskSw, out deskLbl, null));

            ctxSw = MakeToggleSwitch("context-option", "添加到右键菜单", m.ContextMenu, false);
            ctxSw.Checked += (s, e) => m.ContextMenu = true;
            ctxSw.Unchecked += (s, e) => m.ContextMenu = false;
            var ctxRow = MakeToggleRow("添加到右键菜单「使用琉璃看图打开」", ctxSw, out ctxLbl, null);
            ctxRow.Margin = new Thickness(0, 10, 0, 0);
            oStack.Children.Add(ctxRow);

            owSw = MakeToggleSwitch("openwith-option", "加入 Windows 打开方式列表", true, true);
            owSw.ToolTip = "已注册全部受支持的图片格式，用于 Windows 的“选择打开方式”和默认应用页";
            var fixedOw = owSw;
            fixedOw.Click += (s, e) => { fixedOw.IsChecked = true; e.Handled = true; };
            owBadgeTxt = Text("始终注册", 10, FontWeights.SemiBold);
            owBadge = new Border
            {
                Height = 18,
                CornerRadius = new CornerRadius(9),
                Padding = new Thickness(6, 0, 6, 0),
                Margin = new Thickness(7, 0, 0, 0),
                VerticalAlignment = VerticalAlignment.Center,
                Child = owBadgeTxt
            };
            var owRow = MakeToggleRow("加入 Windows 打开方式与默认应用", owSw, out owLbl, owBadge);
            owRow.Margin = new Thickness(0, 10, 0, 0);
            oStack.Children.Add(owRow);

            oCard.Child = oStack;
            optionsStack.Children.Add(oCard);
            stack.Children.Add(optionsStack);

            // Action bar
            actionRow = new Border();
            var actGrid = new Grid();
            actGrid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            actGrid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            actGrid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });

            colChevron = SfGlyph("M 5.5,12 L 10,7.5 L 14.5,12", 1.65);
            collapseBtn = MakeLinkPillWithIcon("收起选项", colChevron, true, CloseCard, "收起自定义选项", out collapseTxt);
            collapseBtn.VerticalAlignment = VerticalAlignment.Center;
            primBtn = MakePrimaryPill("立即安装", PrimaryAction, out primTxt, out primArrow, true);
            Grid.SetColumn(collapseBtn, 0);
            Grid.SetColumn(primBtn, 2);
            actGrid.Children.Add(collapseBtn);
            actGrid.Children.Add(primBtn);
            actionRow.Child = actGrid;
            stack.Children.Add(actionRow);

            foot = Text("免管理员权限 · 静默无捆绑 · 支持 Windows 10 / 11", 11, FontWeights.Normal);
            foot.HorizontalAlignment = HorizontalAlignment.Center;
            foot.Margin = new Thickness(0, 14, 0, 0);
            stack.Children.Add(foot);

            return stack;
        }

        private StackPanel BuildInstallingView(
            out Border logo, out TextBlock title, out TextBlock sub,
            out Border pCard, out TextBlock stageLbl, out TextBlock pctLbl,
            out Border trackBar, out Border fillBar, out Border shimmerBar, out TranslateTransform shimmerTransform, out TextBlock pathLbl,
            out Border cBtn, out TextBlock cBtnText)
        {
            var stack = new StackPanel();

            logo = MakeLogoTile(54, 15, 28);
            logo.HorizontalAlignment = HorizontalAlignment.Center;
            logo.Margin = new Thickness(0, 0, 0, 14);
            title = Text("正在安装琉璃看图", 19, FontWeights.SemiBold);
            title.HorizontalAlignment = HorizontalAlignment.Center;
            title.Margin = new Thickness(0, 0, 0, 5);
            sub = Text("请稍候，正在配置液态玻璃引擎与格式注册", 12.5, FontWeights.Normal);
            sub.HorizontalAlignment = HorizontalAlignment.Center;
            sub.Margin = new Thickness(0, 0, 0, 20);

            pCard = new Border { CornerRadius = new CornerRadius(14), BorderThickness = new Thickness(1), Padding = new Thickness(15, 13, 15, 14), Margin = new Thickness(0, 0, 0, m.PassiveUpdate ? 0 : 20) };
            var pStack = new StackPanel();
            var head = new DockPanel { Margin = new Thickness(0, 0, 0, 10) };
            stageLbl = Text("正在准备安装…", 12, FontWeights.Medium);
            pctLbl = Text("0%", 12.5, FontWeights.SemiBold);
            DockPanel.SetDock(pctLbl, Dock.Right);
            head.Children.Add(pctLbl);
            head.Children.Add(stageLbl);
            pStack.Children.Add(head);

            trackBar = new Border { Height = 7, CornerRadius = new CornerRadius(3.5), ClipToBounds = true };
            fillBar = new Border { Height = 7, Width = 0, CornerRadius = new CornerRadius(3.5), HorizontalAlignment = HorizontalAlignment.Left, ClipToBounds = true };
            shimmerTransform = new TranslateTransform(-90, 0);
            var shimmerGrad = new LinearGradientBrush { StartPoint = new Point(0, 0), EndPoint = new Point(1, 0) };
            shimmerGrad.GradientStops.Add(new GradientStop(Color.FromArgb(0, 255, 255, 255), 0));
            shimmerGrad.GradientStops.Add(new GradientStop(Color.FromArgb(120, 255, 255, 255), 0.5));
            shimmerGrad.GradientStops.Add(new GradientStop(Color.FromArgb(0, 255, 255, 255), 1));
            shimmerGrad.Freeze();
            shimmerBar = new Border
            {
                Width = 90,
                Height = 7,
                HorizontalAlignment = HorizontalAlignment.Left,
                Background = shimmerGrad,
                RenderTransform = shimmerTransform,
                IsHitTestVisible = false
            };
            fillBar.Child = shimmerBar;
            trackBar.Child = fillBar;
            pStack.Children.Add(trackBar);

            pathLbl = Text("", 11, FontWeights.Normal);
            pathLbl.FontFamily = GlassTheme.MonoFont;
            pathLbl.TextTrimming = TextTrimming.CharacterEllipsis;
            pathLbl.Margin = new Thickness(0, 10, 0, 0);
            pStack.Children.Add(pathLbl);
            pCard.Child = pStack;

            cBtn = MakeSecondaryPill("取消安装", 34, 12.5, CancelInstall, "取消安装", out cBtnText);
            cBtn.HorizontalAlignment = HorizontalAlignment.Center;
            cBtn.MinWidth = 112;

            stack.Children.Add(logo);
            stack.Children.Add(title);
            stack.Children.Add(sub);
            stack.Children.Add(pCard);
            stack.Children.Add(cBtn);
            return stack;
        }

        private StackPanel BuildCompletedView(
            out Border logo, out Border badge, out TextBlock title, out TextBlock sub,
            out Border aCard, out Grid collapsedRow, out TextBlock colTitle, out TextBlock colSub,
            out Border openBtn, out TextBlock openBtnTxt, out ShapePath openArrow,
            out StackPanel expandedPanel, out TextBlock headTitle, out Border countBadge, out TextBlock countTxt,
            out Border refreshBtn, out ShapePath refreshGlyph, out Border reopenBtn, out TextBlock reopenTxt, out ShapePath reopenArrow,
            out Border closeBtn, out ShapePath closeGlyphPath, out StackPanel rowsPanel, out TextBlock noteText, out TextBlock guideText,
            out Border lBtn, out TextBlock lBtnTxt, out Border goBtn, out TextBlock goBtnTxt, out ShapePath goArrow)
        {
            var stack = new StackPanel();

            // Logo tile with glowing emerald success badge at bottom-right
            var logoHost = new Grid { Width = 62, Height = 62, HorizontalAlignment = HorizontalAlignment.Center, Margin = new Thickness(0, 0, 0, 12) };
            logo = MakeLogoTile(54, 15, 28);
            logo.HorizontalAlignment = HorizontalAlignment.Center;
            logo.VerticalAlignment = VerticalAlignment.Center;
            var tick = SfGlyph("M 5,10.5 L 8.5,14 L 15,6.5", 2.2);
            tick.Stroke = Brushes.White;
            badge = new Border
            {
                Width = 22,
                Height = 22,
                CornerRadius = new CornerRadius(11),
                BorderThickness = new Thickness(2),
                HorizontalAlignment = HorizontalAlignment.Right,
                VerticalAlignment = VerticalAlignment.Bottom,
                Effect = GlassTheme.Shadow(Color.FromRgb(16, 185, 129), 0.45, 10, 2),
                Child = WrapIcon(tick, 13)
            };
            logoHost.Children.Add(logo);
            logoHost.Children.Add(badge);

            title = Text("安装完成", 20, FontWeights.SemiBold);
            title.HorizontalAlignment = HorizontalAlignment.Center;
            title.Margin = new Thickness(0, 0, 0, 5);
            sub = Text("琉璃看图已准备就绪，点击「立即打开」即可体验", 12.5, FontWeights.Normal);
            sub.HorizontalAlignment = HorizontalAlignment.Center;
            sub.Margin = new Thickness(0, 0, 0, 18);

            // Integrated Default Apps .s-card
            aCard = new Border { CornerRadius = new CornerRadius(14), BorderThickness = new Thickness(1), Padding = new Thickness(14, 12, 14, 12), Margin = new Thickness(0, 0, 0, 20) };
            var aContainer = new StackPanel();

            collapsedRow = new Grid();
            collapsedRow.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            collapsedRow.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            var colText = new StackPanel { VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(0, 0, 12, 0) };
            colTitle = Text("Windows 默认看图器", 12.5, FontWeights.SemiBold);
            colSub = Text("将 .jpg / .png / .webp 等格式交由琉璃看图打开", 11, FontWeights.Normal);
            colSub.Margin = new Thickness(0, 2, 0, 0);
            colText.Children.Add(colTitle);
            colText.Children.Add(colSub);
            openArrow = SfGlyph("M 6.5,13.5 L 13.5,6.5 M 8.5,6.5 L 13.5,6.5 L 13.5,11.5", 1.6);
            openBtn = MakeAccentSoftPill("默认打开方式", openArrow, false, OpenAssociations, "默认打开方式", out openBtnTxt);
            openBtn.VerticalAlignment = VerticalAlignment.Center;
            Grid.SetColumn(colText, 0);
            Grid.SetColumn(openBtn, 1);
            collapsedRow.Children.Add(colText);
            collapsedRow.Children.Add(openBtn);
            aContainer.Children.Add(collapsedRow);

            expandedPanel = new StackPanel();
            var expHead = new DockPanel { Margin = new Thickness(0, 0, 0, 8) };
            var headLeft = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center };
            headTitle = Text("常用图片格式", 12.5, FontWeights.SemiBold);
            countTxt = Text("0/4", 10, FontWeights.SemiBold);
            countBadge = new Border
            {
                Height = 18,
                CornerRadius = new CornerRadius(9),
                Padding = new Thickness(6, 0, 6, 0),
                Margin = new Thickness(7, 0, 0, 0),
                VerticalAlignment = VerticalAlignment.Center,
                Child = countTxt
            };
            headLeft.Children.Add(headTitle);
            headLeft.Children.Add(countBadge);

            closeGlyphPath = SfGlyph("M 6,6 L 14,14 M 14,6 L 6,14", 1.65);
            closeBtn = MakeIconBtn(WrapIcon(closeGlyphPath, 13), CloseAssociations, "关闭常用图片格式", false);
            closeBtn.Width = 24;
            closeBtn.Height = 24;
            closeBtn.CornerRadius = new CornerRadius(12);

            refreshGlyph = SfGlyph("M 15.8,10 A 5.8,5.8 0 1,1 14,5.8 L 15.8,7.4 M 15.8,4.2 L 15.8,7.4 L 12.6,7.4", 1.55);
            refreshBtn = MakeIconBtn(WrapIcon(refreshGlyph, 13), () => RefreshAssociations(false), "刷新当前默认应用状态", false);
            refreshBtn.Width = 24;
            refreshBtn.Height = 24;
            refreshBtn.CornerRadius = new CornerRadius(12);
            refreshBtn.Margin = new Thickness(0, 0, 2, 0);

            reopenArrow = SfGlyph("M 6.5,13.5 L 13.5,6.5 M 8.5,6.5 L 13.5,6.5 L 13.5,11.5", 1.6);
            reopenBtn = MakeLinkPillWithIcon("系统设置", reopenArrow, false, OpenAssociations, "再次打开默认应用设置", out reopenTxt);
            reopenBtn.Margin = new Thickness(0, 0, 2, 0);

            DockPanel.SetDock(closeBtn, Dock.Right);
            DockPanel.SetDock(refreshBtn, Dock.Right);
            DockPanel.SetDock(reopenBtn, Dock.Right);
            expHead.Children.Add(closeBtn);
            expHead.Children.Add(refreshBtn);
            expHead.Children.Add(reopenBtn);
            expHead.Children.Add(headLeft);
            expandedPanel.Children.Add(expHead);

            rowsPanel = new StackPanel();
            expandedPanel.Children.Add(rowsPanel);

            noteText = Text("", 11.5, FontWeights.Normal);
            noteText.TextAlignment = TextAlignment.Center;
            noteText.TextWrapping = TextWrapping.Wrap;
            noteText.Margin = new Thickness(0, 12, 0, 10);
            expandedPanel.Children.Add(noteText);

            guideText = Text(DefaultApps.IsModernWindows
                ? "在系统设置页点击顶部「设为默认值」，返回此窗口后将自动刷新"
                : "在系统默认应用页选择琉璃看图并设置图片格式，返回后自动刷新", 10.5, FontWeights.Normal);
            guideText.TextWrapping = TextWrapping.Wrap;
            guideText.Margin = new Thickness(0, 8, 0, 0);
            expandedPanel.Children.Add(guideText);
            aContainer.Children.Add(expandedPanel);
            aCard.Child = aContainer;

            var ctaRow = new StackPanel { Orientation = Orientation.Horizontal, HorizontalAlignment = HorizontalAlignment.Center };
            lBtn = MakeSecondaryPill("稍后打开", 38, 12.5, () => FinishAndClose(false), "稍后打开", out lBtnTxt);
            lBtn.MinWidth = 104;
            lBtn.Margin = new Thickness(0, 0, 10, 0);
            goBtn = MakePrimaryPill("立即打开", PrimaryAction, out goBtnTxt, out goArrow, true);
            ctaRow.Children.Add(lBtn);
            ctaRow.Children.Add(goBtn);

            stack.Children.Add(logoHost);
            stack.Children.Add(title);
            stack.Children.Add(sub);
            stack.Children.Add(aCard);
            stack.Children.Add(ctaRow);
            return stack;
        }

        private StackPanel BuildFailedView(
            out Border badge, out TextBlock title, out TextBlock msg,
            out Border closeBtn, out TextBlock closeTxt, out Border retryBtn, out TextBlock retryTxt)
        {
            var stack = new StackPanel();
            var alert = SfGlyph("M 10,6.2 L 10,11.2 M 10,14.2 L 10,14.3", 2.1);
            badge = new Border
            {
                Width = 48,
                Height = 48,
                CornerRadius = new CornerRadius(14),
                HorizontalAlignment = HorizontalAlignment.Center,
                Margin = new Thickness(0, 0, 0, 14),
                Child = WrapIcon(alert, 24)
            };
            badge.Tag = alert;

            title = Text("安装未完成", 18.5, FontWeights.SemiBold);
            title.HorizontalAlignment = HorizontalAlignment.Center;
            title.Margin = new Thickness(0, 0, 0, 8);

            msg = Text("", 12.5, FontWeights.Normal);
            msg.TextWrapping = TextWrapping.Wrap;
            msg.TextAlignment = TextAlignment.Center;
            msg.LineHeight = 20;
            msg.Margin = new Thickness(4, 0, 4, 22);

            var row = new StackPanel { Orientation = Orientation.Horizontal, HorizontalAlignment = HorizontalAlignment.Center };
            closeBtn = MakeSecondaryPill("关闭", 36, 12.5, () => FinishAndClose(false), "关闭", out closeTxt);
            closeBtn.MinWidth = 102;
            closeBtn.Margin = new Thickness(0, 0, 10, 0);
            ShapePath unusedArrow;
            retryBtn = MakePrimaryPill("重试安装", RetryFromFailed, out retryTxt, out unusedArrow, false);
            retryBtn.Height = 36;
            retryBtn.CornerRadius = new CornerRadius(18);
            retryBtn.MinWidth = 128;

            row.Children.Add(closeBtn);
            row.Children.Add(retryBtn);

            stack.Children.Add(badge);
            stack.Children.Add(title);
            stack.Children.Add(msg);
            stack.Children.Add(row);
            return stack;
        }

        // ---- Control Factories & Tactile Helpers ----------------------------

        private static TextBlock Text(string caption, double size, FontWeight weight)
        {
            return new TextBlock
            {
                Text = caption,
                FontFamily = GlassTheme.UiFont,
                FontSize = size,
                FontWeight = weight,
                VerticalAlignment = VerticalAlignment.Center
            };
        }

        private static ShapePath SfGlyph(string data, double stroke)
        {
            return new ShapePath
            {
                Data = Geometry.Parse(data),
                StrokeThickness = stroke,
                StrokeStartLineCap = PenLineCap.Round,
                StrokeEndLineCap = PenLineCap.Round,
                StrokeLineJoin = PenLineJoin.Round,
                IsHitTestVisible = false
            };
        }

        private static Viewbox WrapIcon(UIElement glyph, double size)
        {
            var canvas = new Canvas { Width = 20, Height = 20, IsHitTestVisible = false };
            canvas.Children.Add(glyph);
            return new Viewbox { Width = size, Height = size, Child = canvas, IsHitTestVisible = false, VerticalAlignment = VerticalAlignment.Center };
        }

        private static void AttachPressScale(FrameworkElement el, double pressedScale)
        {
            var st = new ScaleTransform(1, 1);
            el.RenderTransformOrigin = new Point(0.5, 0.5);
            el.RenderTransform = st;
            Action<double> anim = target =>
            {
                var ease = new CubicEase { EasingMode = EasingMode.EaseOut };
                var dur = TimeSpan.FromMilliseconds(110);
                st.BeginAnimation(ScaleTransform.ScaleXProperty, new DoubleAnimation(target, dur) { EasingFunction = ease });
                st.BeginAnimation(ScaleTransform.ScaleYProperty, new DoubleAnimation(target, dur) { EasingFunction = ease });
            };
            el.MouseLeftButtonDown += (s, e) => anim(pressedScale);
            el.MouseLeftButtonUp += (s, e) => anim(1.0);
            el.MouseLeave += (s, e) => anim(1.0);
            el.IsVisibleChanged += (s, e) =>
            {
                if (!el.IsVisible)
                {
                    st.BeginAnimation(ScaleTransform.ScaleXProperty, null);
                    st.BeginAnimation(ScaleTransform.ScaleYProperty, null);
                    st.ScaleX = 1.0;
                    st.ScaleY = 1.0;
                }
            };
        }

        private static Border MakeLogoTile(double boxSize, double radius, double iconSize)
        {
            // Exact SVG path from ui/index.html .welcome-logo
            var canvas = new Canvas { Width = 20, Height = 20, IsHitTestVisible = false };
            var frame = new Rectangle
            {
                Width = 14,
                Height = 12,
                RadiusX = 2.8,
                RadiusY = 2.8,
                Stroke = Brushes.White,
                StrokeThickness = 1.65
            };
            Canvas.SetLeft(frame, 3);
            Canvas.SetTop(frame, 4);
            var sun = new Ellipse
            {
                Width = 2.8,
                Height = 2.8,
                Stroke = Brushes.White,
                StrokeThickness = 1.65
            };
            Canvas.SetLeft(sun, 11.6);
            Canvas.SetTop(sun, 6.4);
            var peaks = SfGlyph("M 4.2,14.5 L 8.2,9.9 L 11.4,13.3 L 13.4,11.3 L 15.8,14.5", 1.65);
            peaks.Stroke = Brushes.White;
            canvas.Children.Add(frame);
            canvas.Children.Add(sun);
            canvas.Children.Add(peaks);

            var inner = new Grid();
            inner.Children.Add(new Border
            {
                CornerRadius = new CornerRadius(radius - 0.5),
                BorderBrush = new SolidColorBrush(Color.FromArgb(148, 255, 255, 255)),
                BorderThickness = new Thickness(0, 1, 0, 0),
                IsHitTestVisible = false
            });
            inner.Children.Add(new Viewbox { Width = iconSize, Height = iconSize, Child = canvas, IsHitTestVisible = false });

            return new Border
            {
                Width = boxSize,
                Height = boxSize,
                CornerRadius = new CornerRadius(radius),
                Effect = GlassTheme.Shadow(Color.FromRgb(37, 99, 235), 0.42, 24, 8),
                Child = inner
            };
        }

        private Border MakeFeatureChip(string caption, string iconPath)
        {
            var ic = SfGlyph(iconPath, 1.55);
            chipIcons.Add(ic);
            var icBox = WrapIcon(ic, 12);
            icBox.Margin = new Thickness(0, 0, 4, 0);
            var txt = Text(caption, 11, FontWeights.Medium);
            var row = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center };
            row.Children.Add(icBox);
            row.Children.Add(txt);
            return new Border
            {
                Height = 24,
                CornerRadius = new CornerRadius(12),
                BorderThickness = new Thickness(1),
                Padding = new Thickness(8, 0, 9, 0),
                Margin = new Thickness(3, 0, 3, 0),
                Child = row,
                Tag = txt
            };
        }

        private Border MakeIconBtn(UIElement icon, Action action, string tooltip, bool isClose)
        {
            var b = new Border
            {
                Width = 28,
                Height = 28,
                CornerRadius = new CornerRadius(14),
                Background = Brushes.Transparent,
                Cursor = Cursors.Hand,
                ToolTip = tooltip,
                Child = icon
            };
            AutomationProperties.SetName(b, tooltip);
            AttachPressScale(b, 0.91);
            b.MouseLeftButtonDown += (s, e) => { if (e.ChangedButton == MouseButton.Left) { e.Handled = true; action(); } };
            b.MouseEnter += (s, e) =>
            {
                var t = CurrentTheme();
                b.Background = isClose ? t.DangerBrush : t.IconHoverBg;
                if (isClose) closeGlyph.Stroke = Brushes.White;
            };
            b.MouseLeave += (s, e) =>
            {
                b.Background = Brushes.Transparent;
                if (isClose) closeGlyph.Stroke = CurrentTheme().TextPrimary;
            };
            return b;
        }

        private Border MakePrimaryPill(string caption, Action action, out TextBlock label, out ShapePath arrow, bool showArrow)
        {
            var t = CurrentTheme();
            label = Text(caption, 13, FontWeights.SemiBold);
            label.Foreground = Brushes.White;
            arrow = SfGlyph("M 4,10 L 15.5,10 M 11,5.5 L 15.5,10 L 11,14.5", 1.8);
            arrow.Stroke = Brushes.White;
            var arrowBox = WrapIcon(arrow, 15);
            arrowBox.Margin = new Thickness(6, 0.5, 0, 0);
            arrow.Tag = arrowBox;

            var row = new StackPanel
            {
                Orientation = Orientation.Horizontal,
                HorizontalAlignment = HorizontalAlignment.Center,
                VerticalAlignment = VerticalAlignment.Center,
                Margin = showArrow ? new Thickness(22, 0, 19, 0) : new Thickness(22, 0, 22, 0)
            };
            row.Children.Add(label);
            if (showArrow) row.Children.Add(arrowBox);

            var inner = new Grid();
            inner.Children.Add(new Border
            {
                CornerRadius = new CornerRadius(18.5),
                BorderBrush = new SolidColorBrush(Color.FromArgb(120, 255, 255, 255)),
                BorderThickness = new Thickness(0, 0.9, 0, 0),
                IsHitTestVisible = false
            });
            inner.Children.Add(row);

            var b = new Border
            {
                Height = 38,
                MinWidth = 172,
                CornerRadius = new CornerRadius(19),
                Background = t.AccentGrad,
                Cursor = Cursors.Hand,
                Effect = GlassTheme.Shadow(Color.FromRgb(37, 99, 235), 0.36, 18, 6),
                Child = inner
            };
            AutomationProperties.SetName(b, caption);
            AttachPressScale(b, 0.97);
            b.MouseEnter += (s, e) =>
            {
                b.Background = CurrentTheme().AccentGradHover;
                b.Effect = GlassTheme.Shadow(Color.FromRgb(37, 99, 235), 0.46, 22, 7);
            };
            b.MouseLeave += (s, e) =>
            {
                b.Background = CurrentTheme().AccentGrad;
                b.Effect = GlassTheme.Shadow(Color.FromRgb(37, 99, 235), 0.36, 18, 6);
            };
            b.MouseLeftButtonDown += (s, e) => { if (e.ChangedButton == MouseButton.Left) { e.Handled = true; action(); } };
            return b;
        }

        private Border MakeSecondaryPill(string caption, double height, double fontSize, Action action, string name, out TextBlock label)
        {
            label = Text(caption, fontSize, FontWeights.Medium);
            label.HorizontalAlignment = HorizontalAlignment.Center;
            var b = new Border
            {
                Height = height,
                CornerRadius = new CornerRadius(height / 2.0),
                BorderThickness = new Thickness(1),
                Padding = new Thickness(15, 0, 15, 0),
                Cursor = Cursors.Hand,
                Child = label
            };
            AutomationProperties.SetName(b, name);
            AttachPressScale(b, 0.96);
            b.MouseEnter += (s, e) => { if (b.IsHitTestVisible) b.Background = CurrentTheme().SecondaryBtnHoverBg; };
            b.MouseLeave += (s, e) => { b.Background = CurrentTheme().SecondaryBtnBg; };
            b.MouseLeftButtonDown += (s, e) => { if (e.ChangedButton == MouseButton.Left) { e.Handled = true; action(); } };
            return b;
        }

        private Border MakeSecondaryPillWithIcon(string caption, ShapePath icon, double height, double fontSize, Action action, string name, out TextBlock label)
        {
            label = Text(caption, fontSize, FontWeights.Medium);
            var icBox = WrapIcon(icon, 14);
            icBox.Margin = new Thickness(0, 0, 5, 0);
            var row = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center };
            row.Children.Add(icBox);
            row.Children.Add(label);

            var b = new Border
            {
                Height = height,
                CornerRadius = new CornerRadius(height / 2.0),
                BorderThickness = new Thickness(1),
                Padding = new Thickness(12, 0, 13, 0),
                Cursor = Cursors.Hand,
                Child = row
            };
            AutomationProperties.SetName(b, name);
            AttachPressScale(b, 0.96);
            b.MouseEnter += (s, e) => { if (b.IsHitTestVisible) b.Background = CurrentTheme().SecondaryBtnHoverBg; };
            b.MouseLeave += (s, e) => { b.Background = CurrentTheme().SecondaryBtnBg; };
            b.MouseLeftButtonDown += (s, e) => { if (e.ChangedButton == MouseButton.Left) { e.Handled = true; action(); } };
            return b;
        }

        // Mirrors .welcome-stitch-btn (tinted sky-blue outline pill with crisp vector glyph)
        private Border MakeAccentSoftPill(string caption, ShapePath icon, bool iconFirst, Action action, string name, out TextBlock label)
        {
            label = Text(caption, 11.5, FontWeights.Medium);
            var icBox = WrapIcon(icon, 13);
            icBox.Margin = iconFirst ? new Thickness(0, 0, 4, 0) : new Thickness(4, 0, 0, 0);
            var row = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center };
            if (iconFirst) { row.Children.Add(icBox); row.Children.Add(label); }
            else { row.Children.Add(label); row.Children.Add(icBox); }

            var b = new Border
            {
                Height = 28,
                CornerRadius = new CornerRadius(14),
                BorderThickness = new Thickness(1),
                Padding = new Thickness(11, 0, 9, 0),
                Cursor = Cursors.Hand,
                Child = row
            };
            AutomationProperties.SetName(b, name);
            AttachPressScale(b, 0.96);
            b.MouseEnter += (s, e) => b.Background = CurrentTheme().AccentSoftHoverBg;
            b.MouseLeave += (s, e) => b.Background = CurrentTheme().AccentSoftBg;
            b.MouseLeftButtonDown += (s, e) => { if (e.ChangedButton == MouseButton.Left) { e.Handled = true; action(); } };
            return b;
        }

        private Border MakeLinkPillWithIcon(string caption, ShapePath icon, bool iconFirst, Action action, string name, out TextBlock label)
        {
            label = Text(caption, 11.5, FontWeights.Medium);
            var icBox = WrapIcon(icon, 13);
            icBox.Margin = iconFirst ? new Thickness(0, 0, 4, 0) : new Thickness(3, 0, 0, 0);
            var row = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center };
            if (iconFirst) { row.Children.Add(icBox); row.Children.Add(label); }
            else { row.Children.Add(label); row.Children.Add(icBox); }

            var b = new Border
            {
                Height = 26,
                CornerRadius = new CornerRadius(13),
                Padding = new Thickness(9, 0, 9, 0),
                Background = Brushes.Transparent,
                Cursor = Cursors.Hand,
                Child = row
            };
            AutomationProperties.SetName(b, name);
            AttachPressScale(b, 0.96);
            b.MouseEnter += (s, e) => b.Background = CurrentTheme().TagBg;
            b.MouseLeave += (s, e) => b.Background = Brushes.Transparent;
            b.MouseLeftButtonDown += (s, e) => { if (e.ChangedButton == MouseButton.Left) { e.Handled = true; action(); } };
            return b;
        }

        private static Grid MakeToggleRow(string caption, CheckBox sw, out TextBlock label, Border badge)
        {
            var g = new Grid();
            g.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            g.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });

            var left = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center };
            label = Text(caption, 12, FontWeights.Medium);
            left.Children.Add(label);
            if (badge != null) left.Children.Add(badge);

            sw.VerticalAlignment = VerticalAlignment.Center;
            Grid.SetColumn(left, 0);
            Grid.SetColumn(sw, 1);
            g.Children.Add(left);
            g.Children.Add(sw);
            return g;
        }

        private CheckBox MakeToggleSwitch(string id, string accessibleName, bool initial, bool locked)
        {
            var cb = new CheckBox
            {
                IsChecked = initial,
                Width = 34,
                Height = 19,
                Opacity = locked ? 0.78 : 1.0,
                Cursor = locked ? Cursors.Arrow : Cursors.Hand,
                FocusVisualStyle = null,
                Template = SwitchTemplate(CurrentTheme(), !m.Preview)
            };
            AutomationProperties.SetAutomationId(cb, id);
            AutomationProperties.SetName(cb, accessibleName);
            return cb;
        }

        private static ControlTemplate SwitchTemplate(GlassTheme theme, bool animate)
        {
            var template = new ControlTemplate(typeof(CheckBox));
            var track = new FrameworkElementFactory(typeof(Border));
            track.Name = "Track";
            track.SetValue(FrameworkElement.WidthProperty, 34.0);
            track.SetValue(FrameworkElement.HeightProperty, 19.0);
            track.SetValue(Border.CornerRadiusProperty, new CornerRadius(9.5));
            track.SetValue(Border.BackgroundProperty, theme.SwitchOffBg);

            var grid = new FrameworkElementFactory(typeof(Grid));
            var thumb = new FrameworkElementFactory(typeof(Border));
            thumb.Name = "Thumb";
            thumb.SetValue(FrameworkElement.WidthProperty, 15.0);
            thumb.SetValue(FrameworkElement.HeightProperty, 15.0);
            thumb.SetValue(Border.CornerRadiusProperty, new CornerRadius(7.5));
            thumb.SetValue(Border.BackgroundProperty, Brushes.White);
            thumb.SetValue(FrameworkElement.HorizontalAlignmentProperty, HorizontalAlignment.Left);
            thumb.SetValue(FrameworkElement.VerticalAlignmentProperty, VerticalAlignment.Center);
            thumb.SetValue(FrameworkElement.MarginProperty, new Thickness(2, 0, 0, 0));
            thumb.SetValue(UIElement.EffectProperty, GlassTheme.Shadow(Color.FromRgb(0, 0, 0), 0.28, 4, 1));
            grid.AppendChild(thumb);
            track.AppendChild(grid);
            template.VisualTree = track;

            var on = new Trigger { Property = ToggleButton.IsCheckedProperty, Value = true };
            on.Setters.Add(new Setter(Border.BackgroundProperty, theme.SwitchOnBg, "Track"));
            if (animate)
            {
                var ease = new CubicEase { EasingMode = EasingMode.EaseOut };
                var sbOn = new Storyboard();
                var animOn = new ThicknessAnimation(new Thickness(17, 0, 0, 0), TimeSpan.FromMilliseconds(170)) { EasingFunction = ease };
                Storyboard.SetTargetName(animOn, "Thumb");
                Storyboard.SetTargetProperty(animOn, new PropertyPath(FrameworkElement.MarginProperty));
                sbOn.Children.Add(animOn);
                on.EnterActions.Add(new BeginStoryboard { Storyboard = sbOn });

                var sbOff = new Storyboard();
                var animOff = new ThicknessAnimation(new Thickness(2, 0, 0, 0), TimeSpan.FromMilliseconds(170)) { EasingFunction = ease };
                Storyboard.SetTargetName(animOff, "Thumb");
                Storyboard.SetTargetProperty(animOff, new PropertyPath(FrameworkElement.MarginProperty));
                sbOff.Children.Add(animOff);
                on.ExitActions.Add(new BeginStoryboard { Storyboard = sbOff });
            }
            else
            {
                on.Setters.Add(new Setter(FrameworkElement.MarginProperty, new Thickness(17, 0, 0, 0), "Thumb"));
            }
            template.Triggers.Add(on);
            return template;
        }

        private static ControlTemplate TextBoxTemplate()
        {
            var t = new ControlTemplate(typeof(TextBox));
            var root = new FrameworkElementFactory(typeof(ScrollViewer));
            root.Name = "PART_ContentHost";
            root.SetValue(ScrollViewer.BackgroundProperty, Brushes.Transparent);
            root.SetValue(Control.FocusableProperty, false);
            t.VisualTree = root;
            return t;
        }

        // ---- Theme Application (Live Dark/Light Liquid Glass) ---------------

        private GlassTheme CurrentTheme() { return m.LightTheme ? GlassTheme.Light : GlassTheme.Dark; }

        private void ToggleTheme()
        {
            m.ThemePinnedByUser = true;
            m.LightTheme = !m.LightTheme;
            ApplyTheme();
            Sync(null);
        }

        private void ApplyInputFocusVisual()
        {
            var t = CurrentTheme();
            pathInputShell.BorderBrush = pathFocused ? t.InputFocusBorder : t.InputBorder;
            pathInputShell.BorderThickness = new Thickness(pathFocused ? 1.5 : 1.0);
        }

        private void ApplyTheme()
        {
            var t = CurrentTheme();
            if (!m.Preview)
            {
                IntPtr hwnd = new WindowInteropHelper(window).Handle;
                if (hwnd != IntPtr.Zero) liveBackdropActive = NativeWindow.ApplyBackdrop(hwnd, t.IsLight);
            }

            if (m.PassiveUpdate && liveBackdropActive && !m.Preview)
            {
                windowBackdrop.Background = new SolidColorBrush(t.IsLight
                    ? Color.FromArgb(214, 245, 249, 255)
                    : Color.FromArgb(218, 15, 20, 32));
            }
            else
            {
                windowBackdrop.Background = (liveBackdropActive && !m.Preview) ? t.CanvasBackdropLive : t.CanvasBackdropSolid;
            }
            glowTopLayer.Background = t.AmbientGlowTop;
            glowBottomLayer.Background = t.AmbientGlowBottom;
            windowRim.BorderBrush = t.WindowRim;

            // Multi-layer glass surfaces (pills + center card)
            metaPillSurface.ApplyTheme(t);
            winCapsuleSurface.ApplyTheme(t);
            stepPillSurface.ApplyTheme(t);
            mainCardSurface.ApplyTheme(t);
            if (m.PassiveUpdate)
            {
                mainCardSurface.Shell.Background = Brushes.Transparent;
                mainCardSurface.Shell.BorderBrush = Brushes.Transparent;
                mainCardSurface.Shell.Effect = null;
            }

            metaName.Foreground = t.TextPrimary;
            metaVersionTag.Background = t.TagBg;
            metaVersionText.Foreground = t.TagFg;
            metaSepDot.Fill = t.TextFaint;
            metaSubtitle.Foreground = t.TextMuted;
            winSep.Background = t.Hairline;
            minGlyph.Stroke = t.TextPrimary;
            closeGlyph.Stroke = t.TextPrimary;

            // Theme toggle icon (sun in dark mode, crescent moon in light mode)
            var iconCanvas = new Canvas { Width = 20, Height = 20, IsHitTestVisible = false };
            if (t.IsLight)
            {
                var moon = SfGlyph("M 15.2,12.6 A 5.8,5.8 0 1,1 7.4,4.8 A 4.6,4.6 0 0,0 15.2,12.6 Z", 1.55);
                moon.Stroke = t.TextPrimary;
                iconCanvas.Children.Add(moon);
            }
            else
            {
                var sunCore = new Ellipse { Width = 6.6, Height = 6.6, Stroke = t.TextPrimary, StrokeThickness = 1.55 };
                Canvas.SetLeft(sunCore, 6.7);
                Canvas.SetTop(sunCore, 6.7);
                var rays = SfGlyph("M 10,3.2 L 10,4.8 M 10,15.2 L 10,16.8 M 3.2,10 L 4.8,10 M 15.2,10 L 16.8,10 M 5.2,5.2 L 6.3,6.3 M 13.7,13.7 L 14.8,14.8 M 14.8,5.2 L 13.7,6.3 M 6.3,13.7 L 5.2,14.8", 1.55);
                rays.Stroke = t.TextPrimary;
                iconCanvas.Children.Add(sunCore);
                iconCanvas.Children.Add(rays);
            }
            themeIconHost.Child = iconCanvas;

            foreach (var logo in new[] { welcomeLogoCompact, welcomeLogoExpanded, installLogo, completeLogo })
                logo.Background = t.LogoGrad;

            // Welcome texts, chips & cards
            welcomeTitleCompact.Foreground = t.TextPrimary;
            welcomeSubCompact.Foreground = t.TextMuted;
            welcomeTitleExpanded.Foreground = t.TextPrimary;
            welcomeSubExpanded.Foreground = t.TextMuted;
            foreach (Border chip in featureChips.Children)
            {
                chip.Background = t.ChipBg;
                chip.BorderBrush = t.ChipBorder;
                ((TextBlock)chip.Tag).Foreground = t.TextSecondary;
            }
            foreach (var ic in chipIcons) ic.Stroke = t.AccentBrush;

            foreach (var sc in new[] { welcomeSummaryCard, upgradeChecklistCard, pathCard, optionsCard, progressCard, assocCard })
            {
                sc.Background = t.SubCardBg;
                sc.BorderBrush = t.SubCardBorder;
            }
            upgradeJumpPill.Background = t.ChipBg;
            upgradeJumpPill.BorderBrush = t.ChipBorder;
            upgradeJumpText.Foreground = t.TextPrimary;
            upgradeChannelBadge.Background = t.SuccessSoftBg;
            upgradeChannelText.Foreground = t.SuccessBrush;
            upgradeCheck1Icon.Stroke = t.SuccessBrush;
            upgradeCheck2Icon.Stroke = t.SuccessBrush;
            upgradeCheck1Text.Foreground = t.TextSecondary;
            upgradeCheck2Text.Foreground = t.TextSecondary;
            newerWarnCard.Background = t.DangerSoftBg;
            newerWarnCard.BorderBrush = t.DangerBrush;
            newerWarnText.Foreground = t.TextPrimary;
            summaryFolderIcon.Stroke = t.AccentBrush;
            summaryPathLabel.Foreground = t.TextMuted;
            summaryPathValue.Foreground = t.TextSecondary;
            toggleCustomLink.Background = t.AccentSoftBg;
            toggleCustomLink.BorderBrush = t.AccentSoftBorder;
            toggleCustomLinkText.Foreground = t.AccentBrush;
            customToggleChevron.Stroke = t.AccentBrush;

            pathSectionLabel.Foreground = t.TextMuted;
            pathHintText.Foreground = t.TextFaint;
            optionsSectionLabel.Foreground = t.TextMuted;
            pathInputShell.Background = t.InputBg;
            pathEdit.Foreground = t.TextPrimary;
            pathEdit.CaretBrush = t.AccentBrush;
            pathEdit.SelectionBrush = t.TagBg;
            browseFolderIcon.Stroke = t.TextSecondary;
            ApplyInputFocusVisual();

            desktopLabel.Foreground = t.TextPrimary;
            contextLabel.Foreground = t.TextPrimary;
            openWithLabel.Foreground = t.TextPrimary;
            openWithBadge.Background = t.TagBg;
            openWithBadgeText.Foreground = t.TagFg;
            desktopSwitch.Template = SwitchTemplate(t, !m.Preview);
            contextSwitch.Template = SwitchTemplate(t, !m.Preview);
            openWithSwitch.Template = SwitchTemplate(t, !m.Preview);

            collapseCustomText.Foreground = t.AccentBrush;
            collapseChevron.Stroke = t.AccentBrush;
            welcomePrimaryBtn.Background = t.AccentGrad;
            welcomeFootnote.Foreground = t.TextFaint;

            // Secondary buttons
            foreach (var sb in new[] { browseBtn, cancelBtn, laterBtn, failCloseBtn })
            {
                sb.Background = t.SecondaryBtnBg;
                sb.BorderBrush = t.SecondaryBtnBorder;
            }
            foreach (var st in new[] { browseBtnText, cancelBtnText, laterBtnText, failCloseText })
                st.Foreground = t.TextPrimary;

            // Installing view
            installTitle.Foreground = t.TextPrimary;
            installSub.Foreground = t.TextMuted;
            progressStageLabel.Foreground = t.TextPrimary;
            progressPctLabel.Foreground = t.AccentBrush;
            progressTrack.Background = t.ProgressTrackBg;
            progressFill.Background = t.AccentGrad;
            progressPathLabel.Foreground = t.TextFaint;

            // Completed view
            completeBadge.Background = t.SuccessBrush;
            completeBadge.BorderBrush = t.SuccessBadgeBorder;
            completeTitle.Foreground = t.TextPrimary;
            completeSub.Foreground = t.TextMuted;
            assocCollapsedTitle.Foreground = t.TextPrimary;
            assocCollapsedSub.Foreground = t.TextMuted;
            assocOpenBtn.Background = t.AccentSoftBg;
            assocOpenBtn.BorderBrush = t.AccentSoftBorder;
            assocOpenBtnText.Foreground = t.AccentBrush;
            assocOpenArrow.Stroke = t.AccentBrush;
            assocHeaderTitle.Foreground = t.TextPrimary;
            assocRefreshGlyph.Stroke = t.TextMuted;
            assocReopenText.Foreground = t.AccentBrush;
            assocReopenArrow.Stroke = t.AccentBrush;
            assocCloseGlyph.Stroke = t.TextMuted;
            assocNote.Foreground = t.TextMuted;
            assocGuidance.Foreground = t.TextFaint;
            launchBtn.Background = t.AccentGrad;

            // Failed view
            failBadge.Background = t.DangerSoftBg;
            ((ShapePath)failBadge.Tag).Stroke = t.DangerBrush;
            failTitle.Foreground = t.TextPrimary;
            failMessage.Foreground = t.TextSecondary;
            failRetryBtn.Background = t.AccentGrad;

            foreach (var sep in stepSeps) sep.Stroke = t.TextFaint;
        }

        // ---- State Synchronization & Smooth View Transitions ----------------

        private void AnimateViewIn(FrameworkElement view)
        {
            if (m.Preview) return;
            var ease = new CubicEase { EasingMode = EasingMode.EaseOut };
            var tt = new TranslateTransform(0, 7);
            view.RenderTransform = tt;
            view.Opacity = 0;
            view.BeginAnimation(UIElement.OpacityProperty, new DoubleAnimation(0, 1, TimeSpan.FromMilliseconds(190)) { EasingFunction = ease });
            tt.BeginAnimation(TranslateTransform.YProperty, new DoubleAnimation(7, 0, TimeSpan.FromMilliseconds(210)) { EasingFunction = ease });
        }

        private void SetCardWidth(double targetWidth)
        {
            if (m.Preview || !window.IsLoaded || Math.Abs(mainCardSurface.Shell.Width - targetWidth) < 0.5)
            {
                mainCardSurface.Shell.BeginAnimation(FrameworkElement.WidthProperty, null);
                mainCardSurface.Shell.Width = targetWidth;
                return;
            }
            mainCardSurface.Shell.BeginAnimation(FrameworkElement.WidthProperty,
                new DoubleAnimation(targetWidth, TimeSpan.FromMilliseconds(200))
                {
                    EasingFunction = new CubicEase { EasingMode = EasingMode.EaseOut }
                });
        }

        private void Sync(string property)
        {
            var t = CurrentTheme();
            bool welcome = m.State == AppView.Welcome;
            bool installing = m.State == AppView.Installing;
            bool completed = m.State == AppView.Completed;
            bool failed = m.State == AppView.Failed;

            string ver = m.Version.StartsWith("v", StringComparison.OrdinalIgnoreCase) ? m.Version : "v" + m.Version;
            metaVersionText.Text = ver;
            bool isUpgrade = m.Mode == InstallMode.Upgrade;
            bool isNewer = m.Mode == InstallMode.NewerInstalled;
            metaSubtitle.Text = welcome ? (isUpgrade ? "覆盖升级" : (isNewer ? "版本检查" : "安装向导")) : installing ? (m.PassiveUpdate ? "应用内更新" : "正在安装") : completed ? "安装完成" : "需要处理";
            if (stepLabels[0] != null) stepLabels[0].Text = isUpgrade ? "准备升级" : "准备安装";

            bool wide = (welcome && m.CardExpanded) || (completed && m.AssocVisible);
            if (!m.PassiveUpdate) SetCardWidth(wide ? 476 : (welcome ? 424 : 436));

            welcomeView.Visibility = welcome ? Visibility.Visible : Visibility.Collapsed;
            installingView.Visibility = installing ? Visibility.Visible : Visibility.Collapsed;
            completedView.Visibility = completed ? Visibility.Visible : Visibility.Collapsed;
            failedView.Visibility = failed ? Visibility.Visible : Visibility.Collapsed;

            string visualKey = m.State + ":" + m.CardExpanded + ":" + m.AssocVisible;
            bool viewChanged = visualKey != lastVisualKey;
            lastVisualKey = visualKey;

            // Welcome sub-state
            if (welcome)
            {
                bool exp = m.CardExpanded;
                welcomeCompactHeader.Visibility = exp ? Visibility.Collapsed : Visibility.Visible;
                welcomeSummaryCard.Visibility = exp ? Visibility.Collapsed : Visibility.Visible;
                welcomeFootnote.Visibility = exp ? Visibility.Collapsed : Visibility.Visible;
                welcomeExpandedHeader.Visibility = exp ? Visibility.Visible : Visibility.Collapsed;
                customOptionsPanel.Visibility = exp ? Visibility.Visible : Visibility.Collapsed;
                collapseCustomBtn.Visibility = exp ? Visibility.Visible : Visibility.Collapsed;

                welcomeTitleCompact.Text = isUpgrade ? "升级琉璃看图" : (isNewer ? "已安装更新版本" : "琉璃看图");
                welcomeSubCompact.Text = isUpgrade
                    ? "已检测到旧版，将保留现有配置与默认设置并平滑升级"
                    : (isNewer
                        ? "本机已安装琉璃看图 v" + m.InstalledVersion + "（高于当前安装包 " + ver + "）"
                        : "液态玻璃质感 · 极速看图与矢量化标注编辑");
                bool showJump = !exp && (isUpgrade || isNewer) && !string.IsNullOrWhiteSpace(m.InstalledVersion);
                upgradeJumpRow.Visibility = showJump ? Visibility.Visible : Visibility.Collapsed;
                if (showJump)
                {
                    upgradeJumpText.Text = "v" + m.InstalledVersion + "  →  " + ver;
                    upgradeChannelText.Text = ver.IndexOf('-') >= 0 ? "测试版" : "稳定版";
                }
                featureChips.Visibility = (!exp && m.Mode == InstallMode.Fresh) ? Visibility.Visible : Visibility.Collapsed;
                upgradeChecklistCard.Visibility = (!exp && isUpgrade) ? Visibility.Visible : Visibility.Collapsed;
                newerWarnCard.Visibility = (!exp && isNewer) ? Visibility.Visible : Visibility.Collapsed;
                summaryPathLabel.Text = isUpgrade ? "安装位置（已自动识别）" : "安装位置";
                welcomePrimaryText.Text = isNewer ? "已安装更高版本" : (isUpgrade ? "立即升级" : "立即安装");
                var arrowHost = welcomePrimaryArrow.Tag as FrameworkElement;
                if (arrowHost != null)
                {
                    arrowHost.Visibility = isNewer ? Visibility.Collapsed : Visibility.Visible;
                    var hostRow = arrowHost.Parent as FrameworkElement;
                    if (hostRow != null) hostRow.Margin = isNewer ? new Thickness(22, 0, 22, 0) : new Thickness(22, 0, 19, 0);
                }
                else
                {
                    welcomePrimaryArrow.Visibility = isNewer ? Visibility.Collapsed : Visibility.Visible;
                }
                welcomePrimaryBtn.IsHitTestVisible = !isNewer;
                welcomePrimaryBtn.Opacity = isNewer ? 0.45 : 1.0;

                summaryPathValue.Text = m.InstallPathDisplay;
                summaryPathValue.ToolTip = m.InstallPath;
                if (!pathEdit.IsKeyboardFocused) pathEdit.Text = m.InstallPathDisplay;
                desktopSwitch.IsChecked = m.DesktopShortcut;
                contextSwitch.IsChecked = m.ContextMenu;
                openWithSwitch.IsChecked = true;

                bool existingUpgrade = isUpgrade || (!m.Preview && !string.IsNullOrWhiteSpace(m.InstallPath)
                    && File.Exists(IOPath.Combine(m.InstallPath, "glassview.exe")));
                pathHintText.Text = existingUpgrade
                    ? "检测到已安装版本 · 将保留配置并平滑升级"
                    : "约需 10 MB 可用空间 · 免管理员权限";

                if (exp)
                {
                    Grid.SetColumn(welcomePrimaryBtn, 2);
                    Grid.SetColumnSpan(welcomePrimaryBtn, 1);
                    welcomePrimaryBtn.HorizontalAlignment = HorizontalAlignment.Right;
                }
                else
                {
                    Grid.SetColumn(welcomePrimaryBtn, 0);
                    Grid.SetColumnSpan(welcomePrimaryBtn, 3);
                    welcomePrimaryBtn.HorizontalAlignment = HorizontalAlignment.Center;
                }
                if (viewChanged) AnimateViewIn(exp ? (FrameworkElement)customOptionsPanel : welcomeCompactHeader);
            }

            // Installing sub-state
            if (installing)
            {
                int pct = Math.Max(0, Math.Min(100, m.Progress));
                installTitle.Text = m.Cancelling
                    ? "正在取消安装"
                    : (m.PassiveUpdate ? ("正在更新琉璃看图 " + ver) : (isUpgrade ? "正在升级琉璃看图" : "正在安装琉璃看图"));
                installSub.Text = m.Cancelling
                    ? "正在安全中止，不会残留临时文件"
                    : (m.PassiveUpdate && !string.IsNullOrWhiteSpace(m.FromVersion)
                        ? ("v" + m.FromVersion + " → " + ver + " · 完成后将自动重启")
                        : "请稍候，正在配置液态玻璃引擎与格式注册");
                progressStageLabel.Text = m.Cancelling ? "正在安全中止安装…" : (string.IsNullOrWhiteSpace(m.ProgressText) ? "正在安装琉璃看图…" : m.ProgressText);
                progressPctLabel.Text = pct + "%";
                progressPathLabel.Text = "目标目录：" + m.InstallPathDisplay;
                cancelBtn.Visibility = m.PassiveUpdate ? Visibility.Collapsed : Visibility.Visible;
                bool locked = writing || m.Cancelling;
                cancelBtn.IsHitTestVisible = !locked;
                cancelBtn.Cursor = locked ? Cursors.Arrow : Cursors.Hand;
                cancelBtn.Opacity = locked ? 0.52 : 1.0;
                cancelBtnText.Text = m.Cancelling ? "正在取消…" : (writing ? "写入文件中…" : "取消安装");
                progressShimmer.Visibility = (m.Cancelling || pct >= 100 || m.Preview) ? Visibility.Collapsed : Visibility.Visible;
                if (m.Preview) SetProgressFill(pct / 100.0);
                if (viewChanged) AnimateViewIn(installingView);
            }

            // Completed sub-state
            if (completed)
            {
                completeSub.Text = "琉璃看图 " + ver + " 已就绪，点击「立即打开」即可体验";
                assocCollapsedRow.Visibility = m.AssocVisible ? Visibility.Collapsed : Visibility.Visible;
                assocExpandedPanel.Visibility = m.AssocVisible ? Visibility.Visible : Visibility.Collapsed;
                if (m.AssocVisible) SyncAssociations();
                if (viewChanged) AnimateViewIn(m.AssocVisible ? (FrameworkElement)assocExpandedPanel : completedView);
            }

            // Failed sub-state
            if (failed)
            {
                failTitle.Text = string.IsNullOrWhiteSpace(m.FailTitle) ? "安装未完成" : m.FailTitle;
                failMessage.Text = m.ErrorMessage;
                failCloseText.Text = m.PassiveUpdate ? "取消（保留旧版）" : "关闭";
                failRetryText.Text = (m.PassiveUpdate || m.FailIsLock) ? "重试更新" : "返回安装";
                if (viewChanged) AnimateViewIn(failedView);
            }

            // Bottom step indicator pill (crisp checkmarks for completed stages)
            int activeStep = welcome ? 0 : (installing ? 1 : (completed ? 2 : 1));
            for (int i = 0; i < 3; i++)
            {
                bool done = i < activeStep || (completed && i == 2);
                bool active = i == activeStep && !failed;
                var checkBox = (Viewbox)stepDotHosts[i].Tag;
                if (failed && i == 1)
                {
                    stepDots[i].Visibility = Visibility.Visible;
                    checkBox.Visibility = Visibility.Collapsed;
                    stepDots[i].Fill = t.DangerBrush;
                    stepLabels[i].Foreground = t.DangerBrush;
                    stepLabels[i].FontWeight = FontWeights.SemiBold;
                }
                else if (done)
                {
                    stepDots[i].Visibility = Visibility.Collapsed;
                    checkBox.Visibility = Visibility.Visible;
                    stepChecks[i].Stroke = t.SuccessBrush;
                    stepLabels[i].Foreground = completed && i == 2 ? t.TextPrimary : t.TextSecondary;
                    stepLabels[i].FontWeight = completed && i == 2 ? FontWeights.SemiBold : FontWeights.Normal;
                }
                else if (active)
                {
                    stepDots[i].Visibility = Visibility.Visible;
                    checkBox.Visibility = Visibility.Collapsed;
                    stepDots[i].Fill = t.AccentBrush;
                    stepLabels[i].Foreground = t.TextPrimary;
                    stepLabels[i].FontWeight = FontWeights.SemiBold;
                }
                else
                {
                    stepDots[i].Visibility = Visibility.Visible;
                    checkBox.Visibility = Visibility.Collapsed;
                    stepDots[i].Fill = t.TextFaint;
                    stepLabels[i].Foreground = t.TextFaint;
                    stepLabels[i].FontWeight = FontWeights.Normal;
                }
            }
        }

        private void SyncAssociations()
        {
            var t = CurrentTheme();
            assocRows.Children.Clear();
            if (!m.AssociationsLoaded)
            {
                assocCountBadge.Visibility = Visibility.Collapsed;
                assocNote.Text = m.AssocScanMessage;
                assocNote.Visibility = Visibility.Visible;
                return;
            }
            assocNote.Visibility = Visibility.Collapsed;

            int matchedCount = 0;
            foreach (var r in m.Associations) if (r.State == "matched") matchedCount++;
            int total = m.Associations.Count;
            assocCountBadge.Visibility = total > 0 ? Visibility.Visible : Visibility.Collapsed;
            bool allMatched = total > 0 && matchedCount == total;
            assocCountText.Text = allMatched ? "全部已设" : ("已设 " + matchedCount + "/" + total);
            assocCountBadge.Background = allMatched ? t.SuccessSoftBg : (matchedCount > 0 ? t.TagBg : t.ChipBg);
            assocCountText.Foreground = allMatched ? t.SuccessBrush : (matchedCount > 0 ? t.TagFg : t.TextMuted);

            int idx = 0;
            foreach (var row in m.Associations)
            {
                if (idx > 0)
                    assocRows.Children.Add(new Border { Height = 1, Background = t.Hairline, Margin = new Thickness(0, 2, 0, 2) });

                var g = new Grid { Height = 30 };
                g.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
                g.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
                g.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });

                bool matched = row.State == "matched";
                var extTxt = Text(row.Extension.ToUpperInvariant(), 10.5, FontWeights.SemiBold);
                extTxt.FontFamily = GlassTheme.MonoFont;
                extTxt.Foreground = matched ? t.TagFg : t.TextSecondary;
                extTxt.HorizontalAlignment = HorizontalAlignment.Center;
                var extBadge = new Border
                {
                    Height = 20,
                    MinWidth = 48,
                    CornerRadius = new CornerRadius(10),
                    Padding = new Thickness(8, 0, 8, 0),
                    Background = matched ? t.TagBg : t.ChipBg,
                    VerticalAlignment = VerticalAlignment.Center,
                    Child = extTxt
                };

                var right = new StackPanel { Orientation = Orientation.Horizontal, VerticalAlignment = VerticalAlignment.Center };
                if (matched)
                {
                    var check = SfGlyph("M 5,10.5 L 8.5,14 L 15,6.5", 2.0);
                    check.Stroke = t.SuccessBrush;
                    var checkBox = WrapIcon(check, 13);
                    checkBox.Margin = new Thickness(0, 0, 4, 0);
                    right.Children.Add(checkBox);
                }
                var appTxt = Text(row.AppName ?? "尚未指定", 12, matched ? FontWeights.SemiBold : FontWeights.Normal);
                appTxt.Foreground = matched ? t.SuccessBrush : t.TextMuted;
                right.Children.Add(appTxt);

                Grid.SetColumn(extBadge, 0);
                Grid.SetColumn(right, 2);
                g.Children.Add(extBadge);
                g.Children.Add(right);
                AutomationProperties.SetName(g, row.Extension + "：" + (row.AppName ?? "尚未指定"));
                assocRows.Children.Add(g);
                idx++;
            }
        }

        private void SetProgressFill(double fraction)
        {
            displayedProgress = Math.Max(0, Math.Min(1, fraction));
            double trackW = progressTrack.ActualWidth > 10 ? progressTrack.ActualWidth : 352;
            progressFill.Width = Math.Max(0, Math.Round(trackW * displayedProgress));
        }

        // ---- Lifecycle, Native Messages & Input -----------------------------

        private void OnDragWindow(object sender, MouseButtonEventArgs e)
        {
            if (e.ChangedButton == MouseButton.Left && !m.Preview)
            {
                try { window.DragMove(); } catch { }
            }
        }

        private void OnLoaded()
        {
            if (m.State == AppView.Installing) SetProgressFill(m.Progress / 100.0);
            if (!m.Preview)
            {
                o.WriteTrace("UI ready");
                if (m.PassiveUpdate && m.State == AppView.Welcome)
                    StartInstall();
            }
        }

        private void OnSourceInitialized(object sender, EventArgs e)
        {
            IntPtr hwnd = new WindowInteropHelper(window).Handle;
            var source = HwndSource.FromHwnd(hwnd);
            if (source != null)
            {
                if (source.CompositionTarget != null)
                    source.CompositionTarget.BackgroundColor = Colors.Transparent;
                source.AddHook(WndProc);
            }
            if (!m.Preview)
            {
                NativeWindow.EnsureFramelessStyle(hwnd);
                liveBackdropActive = NativeWindow.ApplyBackdrop(hwnd, m.LightTheme);
                ApplyTheme();
            }
        }

        private IntPtr WndProc(IntPtr hwnd, int msg, IntPtr w, IntPtr l, ref bool handled)
        {
            // WM_NCCALCSIZE: make the entire window rect client area so no Win11 caption bar appears.
            if (msg == 0x0083 && w != IntPtr.Zero)
            {
                handled = true;
                return IntPtr.Zero;
            }
            // ssInstall asks synchronously before writing anything.
            if (msg == 0x8002 && m.State == AppView.Installing)
            {
                handled = true;
                if (m.Cancelling) return IntPtr.Zero;
                writing = true;
                m.ProgressText = "正在写入程序文件…";
                Sync(null);
                o.WriteTrace("writing");
                return new IntPtr(1);
            }
            if (msg == 0x8001 && writing && m.State == AppView.Installing)
            {
                handled = true;
                int percent = 20 + (int)Math.Min(100L, Math.Max(0L, w.ToInt64())) * 79 / 100;
                if (percent > m.Progress)
                {
                    m.Progress = percent;
                    m.ProgressText = percent < 65 ? "正在写入程序文件…" : (percent < 90 ? "正在登记图片格式…" : "正在完成安装…");
                    o.WriteTrace("progress=" + percent);
                    Sync(null);
                }
                return IntPtr.Zero;
            }
            // WM_SETTINGCHANGE: follow Windows dark/light theme changes automatically unless user toggled
            if (msg == 0x001A && !m.Preview && !m.ThemePinnedByUser)
            {
                bool sysLight = NativeWindow.IsWindowsLightTheme();
                if (sysLight != m.LightTheme)
                {
                    m.LightTheme = sysLight;
                    ApplyTheme();
                    Sync(null);
                }
            }
            return IntPtr.Zero;
        }

        private void OnClosing(object s, CancelEventArgs e)
        {
            if (!m.Preview && m.State == AppView.Installing) { e.Cancel = true; CancelInstall(); }
        }

        private void RequestClose()
        {
            if (m.State == AppView.Installing) CancelInstall();
            else FinishAndClose(false);
        }

        private void Minimize() { if (!m.Preview) window.WindowState = WindowState.Minimized; }

        private void OnKeyDown(object s, KeyEventArgs e)
        {
            if (e.Key == Key.Escape)
            {
                if (m.AssocVisible && m.State == AppView.Completed) { CloseAssociations(); e.Handled = true; }
                else if (m.State == AppView.Welcome && m.CardExpanded) { CloseCard(); e.Handled = true; }
                else { RequestClose(); e.Handled = true; }
            }
            else if (e.Key == Key.Enter)
            {
                if (m.State == AppView.Welcome && m.CardExpanded && pathEdit.IsKeyboardFocused) { CommitPath(); e.Handled = true; }
                else if (m.State == AppView.Welcome && !m.CardExpanded && !(Keyboard.FocusedElement is TextBox)) { PrimaryAction(); e.Handled = true; }
                else if (m.State == AppView.Completed && m.AssocVisible) { CloseAssociations(); e.Handled = true; }
                else if (m.State == AppView.Completed) { PrimaryAction(); e.Handled = true; }
                else if (m.State == AppView.Failed) { FinishAndClose(false); e.Handled = true; }
            }
        }

        private void ToggleCard()
        {
            if (m.State != AppView.Welcome) return;
            if (m.CardExpanded) CloseCard();
            else
            {
                m.CardExpanded = true;
                Sync(null);
                pathEdit.Focus();
                pathEdit.CaretIndex = pathEdit.Text.Length;
            }
        }

        private void CloseCard()
        {
            if (!m.CardExpanded || !CommitPath()) return;
            m.CardExpanded = false;
            Sync(null);
        }

        private bool CommitPath()
        {
            string raw = (pathEdit.Text ?? "").Trim().Trim('"');
            if (raw.Length == 0) { pathEdit.Text = m.InstallPathDisplay; return false; }
            raw = Environment.ExpandEnvironmentVariables(raw);
            string error = null;
            if (raw.Length < 3 || raw[1] != ':' || raw[2] != '\\') error = "请输入完整的安装路径";
            else
            {
                try
                {
                    raw = IOPath.GetFullPath(raw).TrimEnd('\\');
                    if (string.Equals(raw, IOPath.GetPathRoot(raw).TrimEnd('\\'), StringComparison.OrdinalIgnoreCase)) error = "不能安装到磁盘根目录";
                    else if (raw.Length > 180) error = "安装路径过长，请选择更短的文件夹";
                    else
                    {
                        string rest = raw.Substring(3);
                        string[] segments = rest.Split(new[] { '\\' }, StringSplitOptions.RemoveEmptyEntries);
                        foreach (string segment in segments)
                        {
                            if (segment == "." || segment == ".." || segment.Trim().Length != segment.Length
                                || segment.EndsWith(".", StringComparison.Ordinal) || segment.IndexOfAny(IOPath.GetInvalidFileNameChars()) >= 0)
                            { error = "安装路径包含无效的文件夹名称"; break; }
                        }
                    }
                }
                catch { error = "安装路径无效"; }
            }
            if (error != null)
            {
                o.WriteTrace("install path rejected: " + error);
                m.State = AppView.Failed;
                m.ErrorMessage = error;
                m.CardExpanded = true;
                Sync(null);
                return false;
            }
            m.InstallPath = raw;
            m.InstallPathDisplay = raw;
            pathEdit.Text = raw;
            pathEdit.CaretIndex = 0;
            pathEdit.ScrollToHome();
            return true;
        }

        private void BrowseFolder()
        {
            try
            {
                using (var d = new System.Windows.Forms.FolderBrowserDialog
                {
                    Description = "选择琉璃看图的安装位置",
                    SelectedPath = Directory.Exists(m.InstallPath) ? m.InstallPath : DefaultInstallPath(),
                    ShowNewFolderButton = true
                })
                {
                    if (d.ShowDialog() == System.Windows.Forms.DialogResult.OK && !string.IsNullOrWhiteSpace(d.SelectedPath))
                    {
                        string selected = d.SelectedPath.TrimEnd('\\');
                        if (!IOPath.GetFileName(selected).Equals("GlassView", StringComparison.OrdinalIgnoreCase))
                            selected = IOPath.Combine(selected, "GlassView");
                        m.InstallPath = selected;
                        m.InstallPathDisplay = selected;
                        pathEdit.Text = selected;
                        summaryPathValue.Text = selected;
                        Sync(null);
                    }
                }
            }
            catch (Exception ex) { o.WriteTrace("folder chooser: " + ex.Message); }
        }

        private void RetryFromFailed()
        {
            if (m.PassiveUpdate || m.FailIsLock)
            {
                StartInstall();
                return;
            }
            m.State = AppView.Welcome;
            Sync(null);
        }

        private void PrimaryAction()
        {
            if (m.Preview) return;
            if (m.State == AppView.Completed) { FinishAndClose(true); return; }
            if (m.State != AppView.Welcome || m.Mode == InstallMode.NewerInstalled || !CommitPath()) return;
            m.CardExpanded = false;
            StartInstall();
        }

        private async void StartInstall()
        {
            writing = false;
            shimmerPhase = 0;
            m.FailIsLock = false;
            m.FailTitle = "安装未完成";
            m.State = AppView.Installing;
            m.Progress = 0;
            m.Cancelling = false;
            m.ProgressText = m.PassiveUpdate ? "正在等待主程序退出…" : "正在准备安装…";
            SetProgressFill(0);
            Sync(null);
            timer.Start();
            o.WriteTrace("installing");
            try
            {
                string target = IOPath.Combine(m.InstallPath, "glassview.exe");
                if (File.Exists(target))
                {
                    // During /PASSIVE_UPDATE the previous GlassView window may still be tearing down.
                    int maxWaitMs = m.PassiveUpdate ? 3500 : 400;
                    int waited = 0;
                    Exception lockEx = null;
                    while (true)
                    {
                        bool retryWait = false;
                        try
                        {
                            using (File.Open(target, FileMode.Open, FileAccess.Write, FileShare.ReadWrite | FileShare.Delete)) { }
                            lockEx = null;
                            break;
                        }
                        catch (Exception ex)
                        {
                            lockEx = ex;
                            if (waited >= maxWaitMs) break;
                            retryWait = true;
                        }
                        if (retryWait)
                        {
                            await Task.Delay(150);
                            waited += 150;
                        }
                    }
                    if (lockEx != null)
                    {
                        var lockers = UiOptions.FindLockingProcesses(target);
                        m.FailIsLock = true;
                        m.FailTitle = "程序文件正被占用";
                        if (lockers.Count > 0)
                        {
                            m.ErrorMessage = "以下程序正在使用琉璃看图：" + string.Join("、", lockers)
                                + "\n请退出相关程序后点击「重试更新」，或点击「取消」保留旧版本。";
                        }
                        else
                        {
                            m.ErrorMessage = "目标程序文件正被占用，请关闭正在运行的琉璃看图窗口后点击「重试更新」。";
                        }
                        o.ExitCode = 5;
                        m.State = AppView.Failed;
                        return;
                    }
                }
                string tasks = "fileassoc" + (m.DesktopShortcut ? ",desktopicon" : "") + (m.ContextMenu ? ",contextmenu" : "");
                string windowArg = "/GLASSVIEW_HWND=" + new WindowInteropHelper(window).Handle.ToInt64();
                string dirArg = "/DIR=" + m.InstallPath;
                using (var engine = new InstallEngine())
                {
                    engine.Extracted = () => window.Dispatcher.Invoke(() =>
                    {
                        m.Progress = 20;
                        m.ProgressText = "正在解包安装组件…";
                        o.WriteTrace("progress=20");
                        Sync(null);
                    });
                    o.ExitCode = await Task.Run(() => engine.Run("/VERYSILENT", "/SP-", "/NORESTART",
                        "/SUPPRESSMSGBOXES", "/NOCLOSEAPPLICATIONS", dirArg, "/TASKS=" + tasks, windowArg));
                }
                o.WriteTrace("engine exit=" + o.ExitCode);
                if (o.ExitCode == 0)
                {
                    m.Progress = 100;
                    SetProgressFill(1);
                    if (m.PassiveUpdate)
                    {
                        m.State = AppView.Completed;
                        FinishAndClose(true);
                        return;
                    }
                    m.State = AppView.Completed;
                }
                else if (m.Cancelling && !writing)
                {
                    o.ExitCode = 2;
                    m.State = AppView.Welcome;
                    FinishAndClose(false);
                    return;
                }
                else
                {
                    m.State = AppView.Failed;
                    m.ErrorMessage = "安装未能完成，请检查安装位置和可用空间后重试（错误码 " + o.ExitCode + "）。";
                }
            }
            catch (Exception ex)
            {
                o.WriteTrace("installation error " + ex);
                o.ExitCode = 4;
                m.State = AppView.Failed;
                m.ErrorMessage = "请关闭正在运行的琉璃看图，并确认安装位置可写后重试。";
            }
            finally { timer.Stop(); }
            m.Cancelling = false;
            Sync(null);
        }

        private void CancelInstall()
        {
            if (m.State != AppView.Installing || m.Cancelling || writing) return;
            m.Cancelling = true;
            o.WriteTrace("cancel requested");
            Sync(null);
        }

        // ---- OS Default Apps Settings + read-back ---------------------------

        private void OpenAssociations()
        {
            if (m.State != AppView.Completed) return;
            m.AssocVisible = true;
            m.AssociationsLoaded = false;
            m.AssocScanMessage = "正在读取 Windows 中的当前设置…";
            Sync(null);
            try { m.Associations = DefaultApps.ReadCurrent(); m.AssociationsLoaded = true; }
            catch { m.Associations.Clear(); }
            Sync(null);
            associationsSawOtherFocus = false;
            associationsAwaitingReturn = true;
            timer.Start();
            associationsUntilUtc = DateTime.UtcNow.AddSeconds(120);
            bool opened = DefaultApps.OpenSettings();
            if (!opened)
            {
                associationsAwaitingReturn = false;
                m.AssocScanMessage = "未能打开系统设置。请按 Win+I 打开 设置 → 应用 → 默认应用。";
                Sync(null);
                return;
            }
            o.WriteTrace("opened default apps settings URI=" + DefaultApps.SettingsUri);
        }

        private void RefreshAfterReturn()
        {
            if (!m.AssocVisible || !associationsAwaitingReturn) return;
            if (DateTime.UtcNow > associationsUntilUtc) { associationsAwaitingReturn = false; return; }
            associationsAwaitingReturn = false;
            RefreshAssociations(true);
        }

        private void RefreshAssociations(bool returned)
        {
            if (!m.AssocVisible) return;
            try
            {
                var rows = DefaultApps.ReadCurrent();
                m.Associations = rows;
                m.AssociationsLoaded = true;
                m.AssocScanning = false;
                Sync(null);
                o.WriteTrace("assoc scan returned=" + returned + " " + string.Join(";", rows.ConvertAll(r => r.Extension + "=" + r.AppName)));
            }
            catch (Exception ex)
            {
                m.AssocScanMessage = "读取 Windows 当前设置失败，请稍后重试。";
                Sync(null);
                o.WriteTrace("assoc scan failed " + ex.Message);
            }
        }

        private void CloseAssociations()
        {
            if (!m.AssocVisible) return;
            associationsAwaitingReturn = false;
            timer.Stop();
            m.AssocVisible = false;
            m.AssociationsLoaded = false;
            m.Associations.Clear();
            Sync(null);
        }

        private void FinishAndClose(bool launch)
        {
            if (launch && m.State == AppView.Completed)
            {
                try { DefaultApps.Launch(IOPath.Combine(m.InstallPath, "glassview.exe"), m.RestoreImage); }
                catch (Exception ex) { o.WriteTrace("launch app: " + ex.Message); }
            }
            window.Close();
        }

        private void Tick()
        {
            if (m.State == AppView.Installing)
            {
                double target = m.Progress / 100.0;
                double next = displayedProgress * 0.82 + target * 0.18;
                SetProgressFill(Math.Abs(next - target) < 0.001 ? target : next);

                if (progressShimmer.Visibility == Visibility.Visible && progressFill.Width > 8)
                {
                    shimmerPhase = (shimmerPhase + 0.022) % 1.0;
                    double span = progressFill.Width + 110;
                    shimmerShift.X = -95 + shimmerPhase * span;
                }
            }
            else if (associationsAwaitingReturn && DateTime.UtcNow <= associationsUntilUtc)
            {
                if (!window.IsActive) associationsSawOtherFocus = true;
                else if (associationsSawOtherFocus) RefreshAfterReturn();
            }
            else timer.Stop();
        }

        public void RenderToFile(string file)
        {
            double renderW = (!double.IsNaN(rootStage.Width) && rootStage.Width > 0) ? rootStage.Width : DesignW;
            double renderH = (!double.IsNaN(rootStage.Height) && rootStage.Height > 0) ? rootStage.Height : DesignH;
            window.WindowStartupLocation = WindowStartupLocation.Manual;
            window.Left = -20000;
            window.Top = -20000;
            window.Show();
            window.UpdateLayout();
            rootStage.Measure(new Size(renderW, renderH));
            rootStage.Arrange(new Rect(0, 0, renderW, renderH));
            rootStage.UpdateLayout();
            if (m.State == AppView.Installing)
            {
                SetProgressFill(Math.Max(0, Math.Min(100, m.Progress)) / 100.0);
                rootStage.UpdateLayout();
            }
            var dv = new DrawingVisual();
            using (var dc = dv.RenderOpen())
            {
                var vb = new VisualBrush(rootStage)
                {
                    Stretch = Stretch.None,
                    AlignmentX = AlignmentX.Left,
                    AlignmentY = AlignmentY.Top,
                    ViewboxUnits = BrushMappingMode.Absolute,
                    Viewbox = new Rect(0, 0, renderW, renderH),
                    Viewport = new Rect(0, 0, renderW, renderH)
                };
                dc.DrawRectangle(vb, null, new Rect(0, 0, renderW, renderH));
            }
            var rtb = new RenderTargetBitmap((int)Math.Round(renderW), (int)Math.Round(renderH), 96, 96, PixelFormats.Pbgra32);
            rtb.Render(dv);
            var enc = new PngBitmapEncoder();
            enc.Frames.Add(BitmapFrame.Create(rtb));
            using (var fs = File.Create(file)) enc.Save(fs);
        }

        public void Dispose()
        {
            timer.Stop();
            if (window.IsVisible) window.Close();
        }
    }
}
