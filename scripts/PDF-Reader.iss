; Compile with scripts/release.ps1. Keep the original AppId and existing
; installation directory so upgrades reuse the same uninstaller and data.
[Setup]
AppId=org.hunlongyu.leafreader
AppName=PDF Reader
AppPublisher=Hunlongyu
AppVersion={#ReaderVersion}
VersionInfoVersion={#ReaderVersion}.0
DefaultDirName={localappdata}\Programs\Hunlongyu\PDF Reader
DisableDirPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
#ifdef Arm64Build
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
OutputBaseFilename=PDF-Reader-{#ReaderVersion}-windows-arm64-setup
#else
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputBaseFilename=PDF-Reader-{#ReaderVersion}-setup
#endif
SetupIconFile=..\assets\pdf-reader.ico
UninstallDisplayIcon={app}\pdf-reader.exe
WizardStyle=modern
Compression=lzma2/fast
SolidCompression=yes
RestartApplications=no
ChangesAssociations=yes

[InstallDelete]
; Only retire the old files for a verified in-place upgrade.
#ifdef Arm64Build
Type: files; Name: "{app}\nsh\assets\nsh-updater.json"; Check: UpgradingFrom('pdf-reader.exe')
#endif
Type: files; Name: "{userprograms}\Leaf PDF.lnk"; Check: UpgradingFrom('leaf-reader.exe')
Type: files; Name: "{app}\leaf-reader.exe"; Check: UpgradingFrom('leaf-reader.exe')
Type: files; Name: "{userprograms}\Glyphly.lnk"; Check: UpgradingFrom('Glyphly.exe')
Type: files; Name: "{app}\Glyphly.exe"; Check: UpgradingFrom('Glyphly.exe')

[Files]
Source: "{#PackageDir}\pdf-reader.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#PackageDir}\pdfium.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#PackageDir}\licenses\*"; DestDir: "{app}\licenses"; Flags: ignoreversion recursesubdirs
Source: "{#PackageDir}\nsh\*"; DestDir: "{app}\nsh"; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{userprograms}\Hunlongyu\PDF Reader"; Filename: "{app}\pdf-reader.exe"; WorkingDir: "{app}"

[Registry]
; Preserve both possible Windows default handlers for existing users. Retire
; the old advertised entries without changing the user's Windows UserChoice.
Root: HKCU; Subkey: "Software\Classes\Glyphly.PDF"; ValueType: string; ValueName: ""; ValueData: "PDF Document"; Flags: dontcreatekey; Check: UpgradingFrom('Glyphly.exe')
Root: HKCU; Subkey: "Software\Classes\Glyphly.PDF\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: """{app}\pdf-reader.exe"",0"; Flags: dontcreatekey; Check: UpgradingFrom('Glyphly.exe')
Root: HKCU; Subkey: "Software\Classes\Glyphly.PDF\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\pdf-reader.exe"" ""%1"""; Flags: dontcreatekey; Check: UpgradingFrom('Glyphly.exe')
Root: HKCU; Subkey: "Software\Classes\Applications\Glyphly.exe"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "PDF Reader"; Flags: dontcreatekey; Check: UpgradingFrom('Glyphly.exe')
Root: HKCU; Subkey: "Software\Classes\Applications\Glyphly.exe"; ValueType: string; ValueName: "NoOpenWith"; ValueData: ""; Flags: dontcreatekey; Check: UpgradingFrom('Glyphly.exe')
Root: HKCU; Subkey: "Software\Classes\Applications\Glyphly.exe\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\pdf-reader.exe"" ""%1"""; Flags: dontcreatekey; Check: UpgradingFrom('Glyphly.exe')
Root: HKCU; Subkey: "Software\Classes\.pdf\OpenWithProgids"; ValueName: "Glyphly.PDF"; Flags: deletevalue; Check: UpgradingFrom('Glyphly.exe')
Root: HKCU; Subkey: "Software\RegisteredApplications"; ValueName: "Glyphly"; Flags: deletevalue; Check: UpgradingFrom('Glyphly.exe')

Root: HKCU; Subkey: "Software\Classes\Hunlongyu.PDFReader.PDF"; ValueType: string; ValueName: ""; ValueData: "PDF Document"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\Hunlongyu.PDFReader.PDF\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: """{app}\pdf-reader.exe"",0"
Root: HKCU; Subkey: "Software\Classes\Hunlongyu.PDFReader.PDF\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\pdf-reader.exe"" ""%1"""

; Use the publisher-specific ProgID in Open With and Settings. Other readers
; may already own the generic Applications\pdf-reader.exe registration.
; On shared keys remove only our named values during uninstall.
Root: HKCU; Subkey: "Software\Classes\.pdf\OpenWithProgids"; ValueType: string; ValueName: "Hunlongyu.PDFReader.PDF"; ValueData: ""; Flags: uninsdeletevalue
Root: HKCU; Subkey: "Software\Hunlongyu\PDFReader"; Flags: uninsdeletekeyifempty
Root: HKCU; Subkey: "Software\Hunlongyu\PDFReader\Capabilities"; ValueType: string; ValueName: "ApplicationName"; ValueData: "PDF Reader"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Hunlongyu\PDFReader\Capabilities"; ValueType: string; ValueName: "ApplicationDescription"; ValueData: "Read, search and navigate local PDF documents."
Root: HKCU; Subkey: "Software\Hunlongyu\PDFReader\Capabilities"; ValueType: string; ValueName: "ApplicationIcon"; ValueData: """{app}\pdf-reader.exe"",0"
Root: HKCU; Subkey: "Software\Hunlongyu\PDFReader\Capabilities\FileAssociations"; ValueType: string; ValueName: ".pdf"; ValueData: "Hunlongyu.PDFReader.PDF"
Root: HKCU; Subkey: "Software\RegisteredApplications"; ValueType: string; ValueName: "Hunlongyu.PDFReader"; ValueData: "Software\Hunlongyu\PDFReader\Capabilities"; Flags: uninsdeletevalue

[Code]
function UpgradingFrom(FileName: String): Boolean;
var
  PreviousIcon: String;
begin
  Result := RegQueryStringValue(HKCU,
    'Software\Microsoft\Windows\CurrentVersion\Uninstall\org.hunlongyu.leafreader_is1',
    'DisplayIcon', PreviousIcon) and
    (CompareText(RemoveQuotes(PreviousIcon), AddBackslash(ExpandConstant('{app}')) + FileName) = 0);
end;
