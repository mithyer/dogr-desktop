# No-op SignTool hook for Inno Setup when SignPath signs artifacts asynchronously outside ISCC.
# Pass 1 generates the uninstaller stub in SignedUninstallerDir; Pass 2 embeds the pre-signed stub
# before SignPath signs the resulting setup executable.
param([Parameter(Mandatory)][string]$File)
$ErrorActionPreference = 'Stop'
if (-not (Test-Path -LiteralPath $File -PathType Leaf)) {
  throw "Expected Inno Setup target file to exist: $File"
}
