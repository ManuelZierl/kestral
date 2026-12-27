# Empties the modified list and the standby list, Windows' cache of file pages,
# so the next launch reads from disk. Needs an elevated shell.
Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"
Add-Type @"
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
public static class FileCache {
    [StructLayout(LayoutKind.Sequential, Pack = 4)]
    struct Privilege { public int Count; public long Luid; public int Attributes; }
    [DllImport("advapi32.dll", SetLastError = true)]
    static extern bool OpenProcessToken(IntPtr process, int access, out IntPtr token);
    [DllImport("advapi32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern bool LookupPrivilegeValue(string system, string name, out long luid);
    [DllImport("advapi32.dll", SetLastError = true)]
    static extern bool AdjustTokenPrivileges(IntPtr token, bool disableAll, ref Privilege state, int length, IntPtr previous, IntPtr returned);
    [DllImport("kernel32.dll")]
    static extern IntPtr GetCurrentProcess();
    [DllImport("ntdll.dll")]
    static extern int NtSetSystemInformation(int kind, ref int command, int length);
    public static void Drop() {
        IntPtr token;
        var privilege = new Privilege { Count = 1, Attributes = 2 };
        if (!OpenProcessToken(GetCurrentProcess(), 0x28, out token) ||
            !LookupPrivilegeValue(null, "SeProfileSingleProcessPrivilege", out privilege.Luid) ||
            !AdjustTokenPrivileges(token, false, ref privilege, 0, IntPtr.Zero, IntPtr.Zero) ||
            Marshal.GetLastWin32Error() != 0) throw new Win32Exception();
        foreach (var operation in new[] { 3, 4 }) { // flush modified list, purge standby list
            var command = operation;
            var status = NtSetSystemInformation(80, ref command, sizeof(int));
            if (status != 0) throw new InvalidOperationException("NtSetSystemInformation: 0x" + status.ToString("x8"));
        }
    }
}
"@
[FileCache]::Drop()
