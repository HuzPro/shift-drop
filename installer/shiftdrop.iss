; ShiftDrop installer. Build with scripts\build-installer.ps1 (it runs ISCC on this file).
#define AppExe "..\target-app\release\shiftdrop.exe"
#define AppVersion GetStringFileInfo(AppExe, PRODUCT_VERSION)

[Setup]
AppId={{8C4F2B7E-6E3A-4F0C-9B8D-5A1E2C3D4F60}
AppName=ShiftDrop
AppVersion={#AppVersion}
AppVerName=ShiftDrop {#AppVersion}
AppPublisher=Huz
AppPublisherURL=https://github.com/HuzPro/shift-drop
AppComments=Drag files, tap Shift, drop them on a wedge.
DefaultDirName={autopf}\ShiftDrop
DefaultGroupName=ShiftDrop
DisableProgramGroupPage=yes
DisableWelcomePage=no
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.22000
OutputDir=..\dist
OutputBaseFilename=ShiftDrop-Setup-{#AppVersion}
SetupIconFile=..\res\shiftdrop.ico
UninstallDisplayIcon={app}\shiftdrop.exe
UninstallDisplayName=ShiftDrop
WizardStyle=modern dynamic windows11
WizardImageFile=..\res\installer\wizard-100.bmp,..\res\installer\wizard-150.bmp,..\res\installer\wizard-200.bmp
WizardImageFileDynamicDark=..\res\installer\wizard-dark-100.bmp,..\res\installer\wizard-dark-150.bmp,..\res\installer\wizard-dark-200.bmp
WizardSmallImageFile=..\res\installer\small-100.bmp,..\res\installer\small-150.bmp,..\res\installer\small-200.bmp
WizardSmallImageFileDynamicDark=..\res\installer\small-dark-100.bmp,..\res\installer\small-dark-150.bmp,..\res\installer\small-dark-200.bmp
Compression=lzma2/ultra64
SolidCompression=yes
LZMAUseSeparateProcess=yes
CloseApplications=no
VersionInfoVersion={#AppVersion}
VersionInfoDescription=ShiftDrop setup

[Messages]
WelcomeLabel2=This will install ShiftDrop on your computer.%n%nDrag files, tap Shift, and drop them on a petal to convert, compress, trim, redact and more. Everything runs on this PC; nothing is uploaded.
FinishedLabel=ShiftDrop is installed. It lives in the tray: start dragging a file and tap Shift to try it.

[Tasks]
Name: startup; Description: "Start ShiftDrop when I sign in"; GroupDescription: "Options:"
Name: contextmenu; Description: "Add ""ShiftDrop…"" to the Explorer right-click menu"; GroupDescription: "Options:"
Name: desktopicon; Description: "Create a desktop shortcut"; GroupDescription: "Shortcuts:"; Flags: unchecked

[Files]
Source: "{#AppExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\vendor\bin\*"; DestDir: "{app}\bin"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "..\vendor\models\cutout.onnx"; DestDir: "{app}\models"; Flags: ignoreversion
Source: "THIRD-PARTY.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\ShiftDrop"; Filename: "{app}\shiftdrop.exe"; AppUserModelID: "Huz.ShiftDrop"; Comment: "Drag files, tap Shift, drop them on a wedge."
Name: "{autoprograms}\ShiftDrop settings"; Filename: "{app}\shiftdrop.exe"; Parameters: "--settings"
Name: "{autodesktop}\ShiftDrop"; Filename: "{app}\shiftdrop.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\shiftdrop.exe"; Parameters: "--integrate {code:Flag|contextmenu} {code:Flag|startup}"; Flags: runhidden waituntilterminated
Filename: "{app}\shiftdrop.exe"; Description: "Launch ShiftDrop"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{app}\shiftdrop.exe"; Parameters: "--quit"; Flags: runhidden waituntilterminated; RunOnceId: "QuitShiftDrop"
Filename: "{app}\shiftdrop.exe"; Parameters: "--unintegrate"; Flags: runhidden waituntilterminated; RunOnceId: "UnintegrateShiftDrop"

[UninstallDelete]
Type: filesandordirs; Name: "{localappdata}\ShiftDrop"

[Code]
function Flag(Param: String): String;
begin
  if WizardIsTaskSelected(Param) then Result := '1' else Result := '0';
end;

{ An upgrade can't replace shiftdrop.exe while it runs, so ask the running copy to quit first. }
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
  Exe: String;
begin
  Exe := ExpandConstant('{app}\shiftdrop.exe');
  if FileExists(Exe) then
    Exec(Exe, '--quit', '', SW_HIDE, ewWaitUntilTerminated, Code);
  Result := '';
end;
