; Instalator Majestic (Inno Setup 6.3 lub nowszy), z usługą Strażnik Majestic.
; ISCC /DFolder=<folder z polecenia "program" narzędzi> instalator.iss
; W Program Files plików programu nie podmieni nic bez praw administratora, a na tym opiera się ochrona strażnika.
#ifndef Folder
  #error Podaj /DFolder=
#endif
#ifndef Nazwa
  #define Nazwa "Majestic"
#endif
#ifndef Guid
  #define Guid "7C0D5E2B-93A1-4C55-8E0F-5B1B6D2A9F47"
#endif
#define Wersja GetVersionNumbersString(Folder + "\Majestic.exe")

[Setup]
AppId={{{#Guid}}
AppName={#Nazwa}
AppVersion={#Wersja}
AppPublisher=Atimaniac
AppPublisherURL=https://github.com/Atimaniac/majestic
VersionInfoVersion={#Wersja}
DefaultDirName={autopf}\{#Nazwa}
; Inny folder mógłby pozwalać na podmianę plików zwykłemu programowi.
DisableDirPage=yes
UsePreviousAppDir=no
DisableProgramGroupPage=yes
UninstallDisplayIcon={app}\Majestic.exe
OutputBaseFilename={#Nazwa}-Setup
SetupIconFile=assets\majestic.ico
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.22000
; Majestic zamyka strażnik (polecenie zatrzymaj), bo jego procesy są przed instalatorem zamknięte.
CloseApplications=no
RestartApplications=no

[Languages]
Name: "pl"; MessagesFile: "compiler:Languages\Polish.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[CustomMessages]
pl.Desktop=Utwórz skrót na pulpicie
en.Desktop=Create a desktop shortcut
pl.Run=Uruchom Majestic
en.Run=Launch Majestic
pl.Guard=Strażnik Majestic nie dał się uruchomić, więc Majestic nie otworzy zapisanych danych. Uruchom instalator jeszcze raz.
en.Guard=The Majestic guard service could not be started, so Majestic cannot open its saved data. Please run Setup again.

[Tasks]
Name: "desktop"; Description: "{cm:Desktop}"; Flags: unchecked

[InstallDelete]
; Stare biblioteki silnika nie mogą zostać obok nowych.
Type: filesandordirs; Name: "{app}\silnik"

[Files]
Source: "{#Folder}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\{#Nazwa}"; Filename: "{app}\Majestic.exe"
Name: "{autodesktop}\{#Nazwa}"; Filename: "{app}\Majestic.exe"; Tasks: desktop

[Run]
Filename: "{app}\Majestic.exe"; Description: "{cm:Run}"; Flags: postinstall nowait skipifsilent runasoriginaluser

[UninstallRun]
; Klucze strażnika zostają w rejestrze. Bez nich nie dałoby się otworzyć sejfu po ponownej instalacji.
Filename: "{app}\majestic-straznik.exe"; Parameters: "usun"; RunOnceId: "straznik"; Flags: runhidden

[Code]
function Guard(Command: String): Boolean;
var Code: Integer;
begin
  Result := Exec(ExpandConstant('{app}\majestic-straznik.exe'), Command, '', SW_HIDE, ewWaitUntilTerminated, Code) and (Code = 0);
end;
var Stopped: Boolean;
function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  if FileExists(ExpandConstant('{app}\majestic-straznik.exe')) then Stopped := Guard('zatrzymaj');
end;
procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then Stopped := False;
  if (CurStep = ssPostInstall) and not Guard('instaluj') then SuppressibleMsgBox(CustomMessage('Guard'), mbError, MB_OK, IDOK);
end;
// Przerwana aktualizacja nie może zostawić zatrzymanej usługi.
procedure DeinitializeSetup;
begin
  if Stopped and FileExists(ExpandConstant('{app}\majestic-straznik.exe')) then Guard('instaluj');
end;
