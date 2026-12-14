# Verify a Windows executable has group icon ID 1 and matching VS_VERSION_INFO, without loading it as code.
# Executable: path to the release binary; ExpectedVersion: optional version string to match ProductVersion.
param(
  [Parameter(Mandatory)][string]$Executable,
  [string]$ExpectedVersion = ''
)
$ErrorActionPreference = 'Stop'
$exe = (Resolve-Path -LiteralPath $Executable).Path
# Load the file as data, not code; check the exact group icon GPUI loads from the executable.
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class DogrIconResource {
  [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
  public static extern IntPtr LoadLibraryEx(string file, IntPtr reserved, uint flags);
  [DllImport("kernel32.dll", EntryPoint = "FindResourceW", SetLastError = true)]
  public static extern IntPtr FindResource(IntPtr module, IntPtr name, IntPtr type);
  [DllImport("kernel32.dll")]
  public static extern bool FreeLibrary(IntPtr module);
}
'@
$module = [DogrIconResource]::LoadLibraryEx($exe, [IntPtr]::Zero, 2)
if ($module -eq [IntPtr]::Zero) { throw 'Could not open the executable as resource data' }
try {
  if ([DogrIconResource]::FindResource($module, [IntPtr]1, [IntPtr]14) -eq [IntPtr]::Zero) {
    throw 'Missing group icon resource ID 1'
  }
} finally {
  [void][DogrIconResource]::FreeLibrary($module)
}
$info = (Get-Item -LiteralPath $exe).VersionInfo
if ($info.ProductName -ne 'Dogr') {
  throw "Unexpected ProductName resource: '$($info.ProductName)'"
}
if ($ExpectedVersion -and $info.ProductVersion -ne $ExpectedVersion) {
  throw "Unexpected ProductVersion resource: '$($info.ProductVersion)' (expected '$ExpectedVersion')"
}
