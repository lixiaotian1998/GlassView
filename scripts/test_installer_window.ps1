# Test a packaged EXE on an isolated desktop. Never click Install or send Enter.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Exe)
$ErrorActionPreference = 'Stop'
$package = Get-Item -LiteralPath $Exe
if ($package.PSIsContainer -or $package.Extension -ne '.exe') { throw 'Expected a setup executable' }
if (!('GlassWindowProbe' -as [type])) {
Add-Type -TypeDefinition @"
using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;

public sealed class GlassWindowProbe : IDisposable {
    [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode)] struct Startup {
        public int size; public string reserved, desktop, title;
        public int left, top, width, height, cols, rows, fill, flags;
        public short show, count; public IntPtr data, input, output, error;
    }
    [StructLayout(LayoutKind.Sequential)] struct ProcessInfo { public IntPtr process, thread; public uint pid, tid; }
    delegate bool Visitor(IntPtr handle, IntPtr data);
    [DllImport("user32",CharSet=CharSet.Unicode,SetLastError=true)] static extern IntPtr CreateDesktop(string name,string device,IntPtr mode,int flags,int access,IntPtr security);
    [DllImport("user32")] static extern bool CloseDesktop(IntPtr desktop);
    [DllImport("user32",SetLastError=true)] static extern bool EnumDesktopWindows(IntPtr desktop,Visitor visit,IntPtr data);
    [DllImport("user32")] static extern bool IsWindowVisible(IntPtr handle);
    [DllImport("user32")] static extern bool IsIconic(IntPtr handle);
    [DllImport("user32",CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr handle,StringBuilder text,int length);
    [DllImport("user32",CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr handle,StringBuilder text,int length);
    [DllImport("user32")] static extern uint GetWindowThreadProcessId(IntPtr handle,out uint pid);
    [DllImport("user32",SetLastError=true)] static extern bool PostMessage(IntPtr handle,int message,int key,int data);
    [DllImport("kernel32",CharSet=CharSet.Unicode,SetLastError=true)] static extern bool CreateProcess(string file,StringBuilder args,IntPtr pa,IntPtr ta,bool inherit,int flags,byte[] env,string cwd,ref Startup start,out ProcessInfo info);
    [DllImport("kernel32",SetLastError=true)] static extern IntPtr CreateJobObject(IntPtr security,string name);
    [DllImport("kernel32",SetLastError=true)] static extern bool SetInformationJobObject(IntPtr job,int kind,byte[] buffer,int size);
    [DllImport("kernel32",SetLastError=true)] static extern bool QueryInformationJobObject(IntPtr job,int kind,byte[] buffer,int size,IntPtr returned);
    [DllImport("kernel32",SetLastError=true)] static extern bool AssignProcessToJobObject(IntPtr job,IntPtr process);
    [DllImport("kernel32",SetLastError=true)] static extern uint ResumeThread(IntPtr thread);
    [DllImport("kernel32")] static extern bool TerminateProcess(IntPtr process,int code);
    [DllImport("kernel32")] static extern bool CloseHandle(IntPtr handle);
    IntPtr desktop, job;
    static void Check(bool ok) { if (!ok) throw new Win32Exception(Marshal.GetLastWin32Error()); }
    public void Start(string file) {
        string name = "GlassProbe_" + Guid.NewGuid().ToString("N");
        desktop = CreateDesktop(name,null,IntPtr.Zero,0,0x1ff,IntPtr.Zero);
        Check(desktop != IntPtr.Zero);
        job = CreateJobObject(IntPtr.Zero,null);
        Check(job != IntPtr.Zero);
        byte[] limits = new byte[IntPtr.Size == 8 ? 144 : 112];
        BitConverter.GetBytes(0x2000).CopyTo(limits,16);
        Check(SetInformationJobObject(job,9,limits,limits.Length));
        var start = new Startup { size=Marshal.SizeOf(typeof(Startup)), desktop=name };
        ProcessInfo info;
        Check(CreateProcess(file,new StringBuilder("\""+file+"\""),IntPtr.Zero,IntPtr.Zero,false,4,
            null,System.IO.Path.GetDirectoryName(file),ref start,out info));
        try {
            Check(AssignProcessToJobObject(job,info.process));
            Check(ResumeThread(info.thread) != uint.MaxValue);
        } catch { TerminateProcess(info.process,1); throw; }
        finally { CloseHandle(info.thread); CloseHandle(info.process); }
    }
    public int Active() {
        var data = new byte[48];
        Check(QueryInformationJobObject(job,1,data,data.Length,IntPtr.Zero));
        return BitConverter.ToInt32(data,40);
    }
    public class Window { public IntPtr Handle; public string Title, ClassName; public uint Pid; public bool Mini; }
    public List<Window> Windows() {
        var result = new List<Window>();
        Check(desktop != IntPtr.Zero);
        bool ok = EnumDesktopWindows(desktop,delegate(IntPtr handle,IntPtr unused) {
            if (!IsWindowVisible(handle)) return true;
            var text = new StringBuilder(1024); var cls = new StringBuilder(256);
            GetWindowText(handle,text,text.Capacity); GetClassName(handle,cls,cls.Capacity);
            uint pid; GetWindowThreadProcessId(handle,out pid);
            result.Add(new Window { Handle=handle, Pid=pid, Title=text.ToString(), ClassName=cls.ToString(), Mini=IsIconic(handle) });
            return true;
        },IntPtr.Zero);
        if (!ok && Marshal.GetLastWin32Error()!=0) Check(false);
        return result;
    }
    public void Send(Window target,int message,int key,int data) {
        foreach (var item in Windows()) if (item.Handle==target.Handle && item.Pid==target.Pid && item.ClassName==target.ClassName && item.Title==target.Title) {
            Check(PostMessage(item.Handle,message,key,data)); return;
        }
        throw new InvalidOperationException("WPF window disappeared");
    }
    public void Dispose() {
        if (job!=IntPtr.Zero) CloseHandle(job);
        if (desktop!=IntPtr.Zero) CloseDesktop(desktop);
        job=desktop=IntPtr.Zero;
    }
}
"@
}

$probe = [GlassWindowProbe]::new()
$clock = [Diagnostics.Stopwatch]::StartNew()
$state = 'startup'
$deadline = 30000
try {
    $probe.Start($package.FullName)
    while ($true) {
        $now = $clock.ElapsedMilliseconds
        if ($now -ge $deadline) { throw "Timeout in $state" }
        $windows = @($probe.Windows())
        if ($windows.ClassName -contains 'TWizardForm') { throw 'Unexpected native Inno wizard' }
        $forms = @($windows | Where-Object Title -CEQ '琉璃看图 — 安装')
        if ($forms.Count -gt 1) { throw 'Duplicate installer windows' }
        $active = $probe.Active()
        if (!$active) {
            if ($state -ne 'closing') { throw "Unexpected installer exit in $state" }
            break
        }
        if ($state -notin 'startup','closing') {
            if ($forms.Count -ne 1 -or $forms[0].Handle -ne $handle) { throw "Lost the original window in $state" }
            if ($active -ne 1) { throw 'Installer launched a child process before Install was clicked' }
        }
        switch ($state) {
            'startup' {
                if ($forms.Count -eq 1 -and $forms[0].ClassName -like 'HwndWrapper*') {
                    $handle = $forms[0].Handle
                    $state = 'welcome'
                    $settle = $now + 1500
                }
            }
            'welcome' {
                if ($now -ge $settle) {
                    $probe.Send($forms[0],0x112,0xf020,0) # SC_MINIMIZE
                    $state = 'minimize'
                    $deadline = $now + 5000
                }
            }
            'minimize' {
                if ($forms[0].Mini) {
                    $probe.Send($forms[0],0x112,0xf120,0) # SC_RESTORE
                    $state = 'restore'
                    $deadline = $now + 5000
                }
            }
            'restore' {
                if (!$forms[0].Mini) {
                    $probe.Send($forms[0],0x10,0,0) # WM_CLOSE
                    $state = 'closing'
                    $deadline = $now + 6000
                }
            }
        }
        Start-Sleep -Milliseconds 40
    }
    Write-Host 'PASS: one welcome window, no native wizard or installer child, minimize/restore/close OK.'
} finally {
    $probe.Dispose()
}
