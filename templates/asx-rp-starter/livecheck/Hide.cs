using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;

public static class AsxHide
{
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct STARTUPINFO { public int cb; public string r, d, t; public int x, y, xs, ys, xc, yc, fill, flags; public short show, r2; public IntPtr r3, i, o, e; }
    [StructLayout(LayoutKind.Sequential)]
    struct PROCESS_INFORMATION { public IntPtr hp, ht; public int pid, tid; }
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool CreateProcess(string app, StringBuilder cmd, IntPtr pa, IntPtr ta, bool inherit, int flags, IntPtr env, string dir, ref STARTUPINFO si, out PROCESS_INFORMATION pi);
    [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern IntPtr CreateDesktop(string name, IntPtr device, IntPtr devmode, int flags, uint access, IntPtr sa);

    public const string DesktopName = "AmericasMQA";
    static IntPtr desktop = IntPtr.Zero;

    /// Starts a program on a separate desktop of its own ("AmericasMQA"), so none of its windows
    /// can ever show on the user's screen, taskbar or Alt-Tab, or take focus. The desktop stays
    /// open as long as this process runs. Environment comes from this process.
    public static int Start(string exe, string args, string dir)
    {
        if (desktop == IntPtr.Zero)
        {
            desktop = CreateDesktop(DesktopName, IntPtr.Zero, IntPtr.Zero, 0, 0x10000000 /*GENERIC_ALL*/, IntPtr.Zero);
            if (desktop == IntPtr.Zero) throw new System.ComponentModel.Win32Exception();
        }
        var si = new STARTUPINFO { cb = Marshal.SizeOf(typeof(STARTUPINFO)), d = "winsta0\\" + DesktopName, flags = 1 | 4 /*USESHOWWINDOW|USEPOSITION*/, x = -32000, y = -32000, show = 4 /*SW_SHOWNOACTIVATE*/ };
        PROCESS_INFORMATION pi;
        if (!CreateProcess(exe, new StringBuilder("\"" + exe + "\" " + args), IntPtr.Zero, IntPtr.Zero, false, 0, IntPtr.Zero, dir, ref si, out pi))
            throw new System.ComponentModel.Win32Exception();
        CloseHandle(pi.hp); CloseHandle(pi.ht);
        return pi.pid;
    }

    delegate bool EnumProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc f, IntPtr l);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out int pid);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern bool IsIconic(IntPtr h);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
    [DllImport("user32.dll")] static extern bool ShowWindow(IntPtr h, int cmd);
    [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
    public struct RECT { public int l, t, r, b; }

    /// Top-level windows of the given processes: "hwnd class x,y visible iconic".
    public static List<IntPtr> Windows(HashSet<int> pids)
    {
        var list = new List<IntPtr>();
        EnumWindows((h, l) => { int p; GetWindowThreadProcessId(h, out p); if (pids.Contains(p) && IsWindowVisible(h)) list.Add(h); return true; }, IntPtr.Zero);
        return list;
    }

    public static string Describe(IntPtr h)
    {
        var sb = new StringBuilder(128); GetClassName(h, sb, 128); RECT r; GetWindowRect(h, out r);
        return string.Format("{0} {1} at {2},{3} {4}x{5} iconic={6} foreground={7}", h, sb, r.l, r.t, r.r - r.l, r.b - r.t, IsIconic(h), GetForegroundWindow() == h);
    }

    [StructLayout(LayoutKind.Sequential)]
    struct WINDOWPLACEMENT { public int length, flags, showCmd; public int minX, minY, maxX, maxY; public RECT normal; }
    [DllImport("user32.dll")] static extern bool GetWindowPlacement(IntPtr h, ref WINDOWPLACEMENT p);
    [DllImport("user32.dll")] static extern bool SetWindowPlacement(IntPtr h, ref WINDOWPLACEMENT p);

    /// Puts the window off every screen and shows it there without activating it, in one step, so
    /// it keeps rendering and never appears on the desktop.
    public static void OffScreen(IntPtr h)
    {
        var p = new WINDOWPLACEMENT(); p.length = Marshal.SizeOf(typeof(WINDOWPLACEMENT));
        GetWindowPlacement(h, ref p);
        int w = p.normal.r - p.normal.l, ht = p.normal.b - p.normal.t;
        if (w <= 0) { w = 1920; ht = 1080; }
        p.normal.l = -32000; p.normal.t = -32000; p.normal.r = -32000 + w; p.normal.b = -32000 + ht;
        p.showCmd = 4; // SW_SHOWNOACTIVATE
        p.flags = 0;
        SetWindowPlacement(h, ref p);
    }

    [DllImport("user32.dll", EntryPoint = "GetWindowLongPtrW")] static extern IntPtr GetWindowLongPtr(IntPtr h, int i);
    [DllImport("user32.dll", EntryPoint = "SetWindowLongPtrW")] static extern IntPtr SetWindowLongPtr(IntPtr h, int i, IntPtr v);
    /// Marks the window as one that never takes activation and has no taskbar button.
    public static void NoActivate(IntPtr h)
    {
        long ex = GetWindowLongPtr(h, -20).ToInt64();
        long want = ex | 0x08000000L /*WS_EX_NOACTIVATE*/ | 0x80L /*WS_EX_TOOLWINDOW*/;
        if (want != ex) SetWindowLongPtr(h, -20, new IntPtr(want));
    }

    public static bool IsOffScreen(IntPtr h) { RECT r; GetWindowRect(h, out r); return !IsIconic(h) && (r.r <= 0 || r.l <= -20000); }

    // Audio: mute every session that belongs to one of the given processes. Every COM result is
    // checked, because a device or session can disappear between calls.
    [ComImport, Guid("BCDE0395-E52F-467C-8E3D-C4579291692E")] class MMDeviceEnumerator { }
    [ComImport, Guid("A95664D2-9614-4F35-A746-DE8DB63617E6"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IMMDeviceEnumerator {
        [PreserveSig] int EnumAudioEndpoints(int flow, int mask, out IMMDeviceCollection c);
        [PreserveSig] int GetDefaultAudioEndpoint(int flow, int role, out IMMDevice d); }
    [ComImport, Guid("0BD7A1BE-7A1A-44DB-8397-CC5392387B5E"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IMMDeviceCollection { [PreserveSig] int GetCount(out uint n); [PreserveSig] int Item(uint i, out IMMDevice d); }
    [ComImport, Guid("D666063F-1587-4E43-81F1-B948E807363F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IMMDevice { [PreserveSig] int Activate(ref Guid iid, int ctx, IntPtr p, [MarshalAs(UnmanagedType.IUnknown)] out object o); }
    [ComImport, Guid("77AA99A0-1BD6-484F-8BC7-2C654C9A9B6F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IAudioSessionManager2 { int Unused1(); int Unused2(); [PreserveSig] int GetSessionEnumerator(out IAudioSessionEnumerator e); }
    [ComImport, Guid("E2F5BB11-0570-40CA-ACDD-3AA01277DEE8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IAudioSessionEnumerator { [PreserveSig] int GetCount(out int n); [PreserveSig] int GetSession(int i, out IAudioSessionControl2 s); }
    [ComImport, Guid("bfb7ff88-7239-4fc9-8fa2-07c950be9c6d"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IAudioSessionControl2 {
        int U0(); int U1(); int U2(); int U3(); int U4(); int U5(); int U6(); int U7(); int U8(); int U9(); int U10();
        [PreserveSig] int GetProcessId(out uint pid); }
    [ComImport, Guid("87CE5498-68D6-44E5-9215-6DA47EF883D8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface ISimpleAudioVolume {
        [PreserveSig] int SetMasterVolume(float v, ref Guid c); [PreserveSig] int GetMasterVolume(out float v);
        [PreserveSig] int SetMute(bool m, ref Guid c); [PreserveSig] int GetMute(out bool m); }

    /// Mutes sessions of the given processes on every active output device and sets their volume
    /// to 0; returns "muted/found", where muted counts sessions that read back muted and silent.
    public static string Mute(HashSet<int> pids)
    {
        int found = 0, muted = 0;
        var en = (IMMDeviceEnumerator)new MMDeviceEnumerator();
        IMMDeviceCollection devs;
        if (en.EnumAudioEndpoints(0 /*render*/, 1 /*active*/, out devs) != 0 || devs == null) return "0/0";
        uint n; devs.GetCount(out n);
        var iid = typeof(IAudioSessionManager2).GUID;
        for (uint i = 0; i < n; i++)
        {
            try
            {
                IMMDevice d; object o;
                if (devs.Item(i, out d) != 0 || d == null) continue;
                if (d.Activate(ref iid, 23, IntPtr.Zero, out o) != 0 || o == null) continue;
                IAudioSessionEnumerator se;
                if (((IAudioSessionManager2)o).GetSessionEnumerator(out se) != 0 || se == null) continue;
                int c; se.GetCount(out c);
                for (int j = 0; j < c; j++)
                {
                    IAudioSessionControl2 s;
                    if (se.GetSession(j, out s) != 0 || s == null) continue;
                    uint pid; if (s.GetProcessId(out pid) != 0 || !pids.Contains((int)pid)) continue;
                    found++;
                    var v = (ISimpleAudioVolume)s; var g = Guid.Empty;
                    v.SetMasterVolume(0f, ref g); v.SetMute(true, ref g);
                    bool m; float level; v.GetMute(out m); v.GetMasterVolume(out level);
                    if (m && level < 0.001f) muted++;
                }
            }
            catch (COMException) { }
            catch (InvalidCastException) { }
        }
        return muted + "/" + found;
    }
}
