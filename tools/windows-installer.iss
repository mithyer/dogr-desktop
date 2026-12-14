; Inno Setup 6 installer script for Dogr Desktop (Windows x64, per-user non-admin install).
; TEST:tools/test-windows-package.py[WindowsPackageTests.test_installer_script_requirements]

#ifndef AppVersion
  #error "AppVersion must be defined"
#endif
#ifndef SourceRoot
  #error "SourceRoot must be defined"
#endif
#ifndef StagingDir
  #error "StagingDir must be defined"
#endif
#ifndef OutputDir
  #error "OutputDir must be defined"
#endif
#ifndef OutputBaseFilename
  #error "OutputBaseFilename must be defined"
#endif

[Setup]
; Fixed AppId so upgrades replace the same per-user installation cleanly.
AppId={{B9F27B43-2C12-4F4A-9B0D-7F3E288E8410}}
AppName=Dogr
AppVersion={#AppVersion}
AppVerName=Dogr {#AppVersion}
AppPublisher=Dogr
AppPublisherURL=https://dogr.dev/desktop
AppSupportURL=https://dogr.dev/support/
AppUpdatesURL=https://github.com/mithyer/dogr-desktop/releases
VersionInfoVersion={#AppVersion}.0
VersionInfoProductName=Dogr
VersionInfoProductVersion={#AppVersion}
VersionInfoCompany=Dogr
VersionInfoDescription=Dogr Desktop
DefaultDirName={localappdata}\Programs\Dogr
DefaultGroupName=Dogr
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
SetupIconFile={#SourceRoot}\crates\dogr-app\assets\windows\dogr.ico
UninstallDisplayIcon={app}\Dogr.exe
OutputDir={#OutputDir}
OutputBaseFilename={#OutputBaseFilename}
CloseApplications=yes
CloseApplicationsFilter=Dogr.exe
RestartApplications=yes
#ifdef SignUninstaller
  #ifndef SignedUninstallerDir
    #error "SignedUninstallerDir must be defined when SignUninstaller is enabled"
  #endif
SignedUninstaller=yes
SignedUninstallerDir={#SignedUninstallerDir}
SignTool=dogr
#else
SignedUninstaller=no
#endif

[Languages]
; Support both `Languages\` (Inno Setup 6.5+) and `Languages\Unofficial\` (older 6.x installs such as GitHub windows-2022).
Name: "en"; MessagesFile: "compiler:Default.isl"
#if FileExists(AddBackslash(CompilerPath) + "Languages\German.isl")
Name: "de"; MessagesFile: "compiler:Languages\German.isl"
#elif FileExists(AddBackslash(CompilerPath) + "Languages\Unofficial\German.isl")
Name: "de"; MessagesFile: "compiler:Languages\Unofficial\German.isl"
#endif
#if FileExists(AddBackslash(CompilerPath) + "Languages\Spanish.isl")
Name: "es"; MessagesFile: "compiler:Languages\Spanish.isl"
#elif FileExists(AddBackslash(CompilerPath) + "Languages\Unofficial\Spanish.isl")
Name: "es"; MessagesFile: "compiler:Languages\Unofficial\Spanish.isl"
#endif
#if FileExists(AddBackslash(CompilerPath) + "Languages\Korean.isl")
Name: "ko"; MessagesFile: "compiler:Languages\Korean.isl"
#elif FileExists(AddBackslash(CompilerPath) + "Languages\Unofficial\Korean.isl")
Name: "ko"; MessagesFile: "compiler:Languages\Unofficial\Korean.isl"
#endif
#if FileExists(AddBackslash(CompilerPath) + "Languages\Japanese.isl")
Name: "ja"; MessagesFile: "compiler:Languages\Japanese.isl"
#elif FileExists(AddBackslash(CompilerPath) + "Languages\Unofficial\Japanese.isl")
Name: "ja"; MessagesFile: "compiler:Languages\Unofficial\Japanese.isl"
#endif
#if FileExists(AddBackslash(CompilerPath) + "Languages\ChineseSimplified.isl")
Name: "zh"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"
#elif FileExists(AddBackslash(CompilerPath) + "Languages\Unofficial\ChineseSimplified.isl")
Name: "zh"; MessagesFile: "compiler:Languages\Unofficial\ChineseSimplified.isl"
#endif
#if FileExists(AddBackslash(CompilerPath) + "Languages\ChineseTraditional.isl")
Name: "zh_tw"; MessagesFile: "compiler:Languages\ChineseTraditional.isl"
#elif FileExists(AddBackslash(CompilerPath) + "Languages\Unofficial\ChineseTraditional.isl")
Name: "zh_tw"; MessagesFile: "compiler:Languages\Unofficial\ChineseTraditional.isl"
#endif
#if FileExists(AddBackslash(CompilerPath) + "Languages\Russian.isl")
Name: "ru"; MessagesFile: "compiler:Languages\Russian.isl"
#elif FileExists(AddBackslash(CompilerPath) + "Languages\Unofficial\Russian.isl")
Name: "ru"; MessagesFile: "compiler:Languages\Unofficial\Russian.isl"
#endif
#if FileExists(AddBackslash(CompilerPath) + "Languages\Italian.isl")
Name: "it"; MessagesFile: "compiler:Languages\Italian.isl"
#elif FileExists(AddBackslash(CompilerPath) + "Languages\Unofficial\Italian.isl")
Name: "it"; MessagesFile: "compiler:Languages\Unofficial\Italian.isl"
#endif
#if FileExists(AddBackslash(CompilerPath) + "Languages\French.isl")
Name: "fr"; MessagesFile: "compiler:Languages\French.isl"
#elif FileExists(AddBackslash(CompilerPath) + "Languages\Unofficial\French.isl")
Name: "fr"; MessagesFile: "compiler:Languages\Unofficial\French.isl"
#endif
#if FileExists(AddBackslash(CompilerPath) + "Languages\BrazilianPortuguese.isl")
Name: "pt"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"
#elif FileExists(AddBackslash(CompilerPath) + "Languages\Unofficial\BrazilianPortuguese.isl")
Name: "pt"; MessagesFile: "compiler:Languages\Unofficial\BrazilianPortuguese.isl"
#endif
#if FileExists(AddBackslash(CompilerPath) + "Languages\Turkish.isl")
Name: "tr"; MessagesFile: "compiler:Languages\Turkish.isl"
#elif FileExists(AddBackslash(CompilerPath) + "Languages\Unofficial\Turkish.isl")
Name: "tr"; MessagesFile: "compiler:Languages\Unofficial\Turkish.isl"
#endif

[CustomMessages]
VcDownloadTitle=Installing prerequisites
VcDownloadDesc=Downloading Microsoft Visual C++ Redistributable (x64)...
VcInstallDesc=Installing Microsoft Visual C++ Redistributable (x64)...
VcDownloadFailed=Could not download Microsoft Visual C++ Redistributable (x64): %1%n%nInstall it manually from:%n%2
VcVerifyFailed=The downloaded Microsoft Visual C++ Redistributable could not be verified as signed by Microsoft Corporation.
VcInstallFailed=Microsoft Visual C++ Redistributable (x64) installation failed (code %1).

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#StagingDir}\Dogr.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StagingDir}\build-info.json"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StagingDir}\Third-Party-Notices.html"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceRoot}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Dogr"; Filename: "{app}\Dogr.exe"
Name: "{autodesktop}\Dogr"; Filename: "{app}\Dogr.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\Dogr.exe"; Description: "{cm:LaunchProgram,Dogr}"; Flags: nowait postinstall skipifsilent

[Code]
const
  VCRedistUrl = 'https://aka.ms/vs/17/release/vc_redist.x64.exe';
  VCRedistRegKey = 'SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\X64';

var
  DownloadPage: TDownloadWizardPage;
  VcNeedsRestart: Boolean;

{ Return True when the VS 2022 x64 C++ runtime (14.40+) is missing. }
function VCRedistNeedsInstall: Boolean;
var
  Installed, Major, Minor: Cardinal;
begin
  Result := True;
  if RegQueryDWordValue(HKLM, VCRedistRegKey, 'Installed', Installed) and
     (Installed = 1) and
     RegQueryDWordValue(HKLM, VCRedistRegKey, 'Major', Major) and
     RegQueryDWordValue(HKLM, VCRedistRegKey, 'Minor', Minor) then
  begin
    if (Major > 14) or ((Major = 14) and (Minor >= 40)) then
      Result := False;
  end;
end;

function OnDownloadProgress(const Url, FileName: String; const Progress, ProgressMax: Int64): Boolean;
begin
  Result := True;
end;

procedure InitializeWizard;
begin
  VcNeedsRestart := False;
  DownloadPage := CreateDownloadPage(
    CustomMessage('VcDownloadTitle'),
    CustomMessage('VcDownloadDesc'),
    @OnDownloadProgress
  );
end;

{ Check that the downloaded VC++ redistributable carries a valid Microsoft Authenticode signature. }
function VerifyMicrosoftSignature(const FilePath: String): Boolean;
var
  PowerShellExe, SafePath, Script, Args: String;
  ResultCode: Integer;
begin
  Result := False;
  PowerShellExe := ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe');
  SafePath := FilePath;
  StringChangeEx(SafePath, '''', '''''', True);
  Script :=
    '$sig = Get-AuthenticodeSignature -LiteralPath ''' + SafePath + '''; ' +
    'if ($sig.Status -ne ''Valid'' -or $sig.SignerCertificate.Subject -notmatch ''O=Microsoft Corporation'') { exit 1 }';
  Args := '-NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "' + Script + '"';
  if Exec(PowerShellExe, Args, '', SW_HIDE, ewWaitUntilTerminated, ResultCode) then
    Result := (ResultCode = 0);
end;

function InstallDownloadedVCRedist(var NeedsRestart: Boolean; var ErrorText: String): Boolean;
var
  TmpPath: String;
  ResultCode: Integer;
begin
  Result := False;
  TmpPath := ExpandConstant('{tmp}\vc_redist.x64.exe');
  if not VerifyMicrosoftSignature(TmpPath) then
  begin
    ErrorText := CustomMessage('VcVerifyFailed');
    Exit;
  end;
  if not Exec(TmpPath, '/install /quiet /norestart', '', SW_HIDE, ewWaitUntilTerminated, ResultCode) then
  begin
    ErrorText := FmtMessage(CustomMessage('VcInstallFailed'), ['exec failed']);
    Exit;
  end;
  if (ResultCode = 1641) or (ResultCode = 3010) then
  begin
    NeedsRestart := True;
    VcNeedsRestart := True;
    Result := True;
    Exit;
  end;
  if ResultCode <> 0 then
  begin
    ErrorText := FmtMessage(CustomMessage('VcInstallFailed'), [IntToStr(ResultCode)]);
    Exit;
  end;
  Result := True;
end;

function NextButtonClick(CurPageID: Integer): Boolean;
var
  DummyRestart: Boolean;
  ErrorText: String;
begin
  Result := True;
  if (CurPageID = wpReady) and (not WizardSilent) and VCRedistNeedsInstall then
  begin
    DownloadPage.Clear;
    DownloadPage.Add(VCRedistUrl, 'vc_redist.x64.exe', '');
    DownloadPage.Show;
    try
      try
        DownloadPage.Download;
        DownloadPage.SetText(CustomMessage('VcInstallDesc'), 'vc_redist.x64.exe');
        DummyRestart := False;
        if not InstallDownloadedVCRedist(DummyRestart, ErrorText) then
        begin
          SuppressibleMsgBox(ErrorText, mbCriticalError, MB_OK, IDOK);
          Result := False;
        end;
      except
        if DownloadPage.AbortedByUser then
          Log('Microsoft Visual C++ Redistributable download aborted by user.')
        else
          SuppressibleMsgBox(
            FmtMessage(CustomMessage('VcDownloadFailed'), [GetExceptionMessage, VCRedistUrl]),
            mbCriticalError,
            MB_OK,
            IDOK
          );
        Result := False;
      end;
    finally
      DownloadPage.Hide;
    end;
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  ErrorText: String;
begin
  Result := '';
  if WizardSilent and VCRedistNeedsInstall then
  begin
    try
      DownloadTemporaryFile(VCRedistUrl, 'vc_redist.x64.exe', '', nil);
      if not InstallDownloadedVCRedist(NeedsRestart, ErrorText) then
        Result := ErrorText;
    except
      Result := FmtMessage(CustomMessage('VcDownloadFailed'), [GetExceptionMessage, VCRedistUrl]);
    end;
  end;
end;

function NeedRestart: Boolean;
begin
  Result := VcNeedsRestart;
end;
