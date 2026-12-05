# Set up the compiler environment for subsequent native Windows GitHub Actions steps.
# TEST:tools/test-desktop-publish.py[PublishTests.test_github_workflow_waits_for_all_builds_before_publication]
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
$vs = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (-not $vs) { throw 'Visual Studio x64 build tools are missing' }
Import-Module (Join-Path $vs 'Common7\Tools\Microsoft.VisualStudio.DevShell.dll')
Enter-VsDevShell -VsInstallPath $vs -SkipAutomaticLocation -DevCmdArguments '-arch=amd64 -host_arch=amd64'
Get-Command link.exe, dumpbin.exe -ErrorAction Stop | Select-Object -ExpandProperty Source
# Persist only the compiler environment; other job variables are not exported.
foreach ($key in @('PATH', 'INCLUDE', 'LIB', 'LIBPATH', 'VSINSTALLDIR', 'VCINSTALLDIR', 'VCToolsInstallDir', 'VCToolsVersion', 'WindowsSdkDir', 'WindowsSDKVersion', 'UniversalCRTSdkDir', 'UCRTVersion')) {
  $value = [Environment]::GetEnvironmentVariable($key)
  if ($value) { "$key=$value" >> $env:GITHUB_ENV }
}
$fxc = Join-Path $env:WindowsSdkDir "bin\$($env:WindowsSDKVersion.TrimEnd('\'))\x64\fxc.exe"
if (-not (Test-Path -LiteralPath $fxc -PathType Leaf)) { throw 'The Windows SDK fxc.exe is missing' }
"GPUI_FXC_PATH=$fxc" >> $env:GITHUB_ENV
$llvm = Join-Path $env:ProgramFiles 'LLVM\bin'
if (-not (Test-Path -LiteralPath (Join-Path $llvm 'libclang.dll') -PathType Leaf)) { throw 'LLVM libclang.dll is missing' }
"LIBCLANG_PATH=$llvm" >> $env:GITHUB_ENV

# rust-toolchain.toml selects Rust; explicit target installation avoids runner defaults.
rustup target add $env:DOGR_TRIPLE
rustc -vV
$zip = Join-Path $env:RUNNER_TEMP 'dogr-zig-0.17.1.zip'
$root = Join-Path $env:RUNNER_TEMP 'dogr-zig'
curl.exe --fail --silent --show-error --location --retry 2 --max-time 240 'https://ziglang.org/download/0.17.1/zig-x86_64-windows-0.17.1.zip' --output $zip
$expected = 'b03f477a1943673e02aca0f570e8030dffd536ce1f45cbc4d3326ec31159562e'
if ((Get-FileHash -Algorithm SHA256 -LiteralPath $zip).Hash -ne $expected) { throw 'Zig archive hash mismatch' }
Expand-Archive -LiteralPath $zip -DestinationPath $root
Remove-Item -LiteralPath $zip
$zig = Join-Path $root 'zig-x86_64-windows-0.17.1\zig.exe'
if ((& $zig version) -ne '0.17.1') { throw 'Unexpected Zig version' }
"ZIG=$zig" >> $env:GITHUB_ENV
