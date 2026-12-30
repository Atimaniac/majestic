# Majestic

![Ekran startowy](zrzuty/1-start.png)

Przeglądarka dla Windows 11: interfejs w Rust i Slint, strony wyświetla Ladybird (tag 2026.52.1). Reklamy blokuje wbudowana w Ladybirda osłona `adblock-rust` z listami używanymi przez Brave. To prototyp, a Ladybird jest w wersji alfa.

## Pobieranie (wersja portable)

1. Pobierz plik ZIP z zakładki [Releases](https://github.com/Atimaniac/majestic/releases) i rozpakuj go w krótkiej ścieżce, na przykład `C:\Majestic`.
2. Uruchom `Majestic.exe`. Niczego nie trzeba instalować.

Zakładki, historia, ustawienia i sejf leżą w folderze `dane` obok programu, więc możesz go przenosić razem z danymi. Wyjątkiem są sejf haseł i połączenie z Google: szyfruje je konto Windows, dlatego na innym komputerze Majestic założy obok drugi, pusty sejf, a pierwszy zostawi nietknięty. Hasła przeniesiesz kopią na Dysku Google. Usunięcie pliku `portable.txt` przełącza program na dane w profilu Windows.

Potrzebny jest 64-bitowy Windows 11 i procesor z SSE4.2. Program nie ma podpisu cyfrowego, więc Windows może przy pierwszym uruchomieniu pokazać ostrzeżenie. Pierwsza strona po rozpakowaniu może ładować się nawet minutę, następne otwierają się od razu.

## Jak to działa

`Majestic.exe` uruchamia `silnik/bin/majestic-silnik.exe` i rozmawia z nim wierszami JSON. Ten łącznik (`silnik/src`) jest interfejsem dla procesów Ladybirda, a strona ma własne okno wewnątrz okna Majestic. Awaria silnika nie zamyka przeglądarki.

Cały kod Majestic jest w Rust, a wygląd okna w Slint. Sam Ladybird jest osobnym projektem w C++ i Rust, z niewielką łatką `silnik/ladybird.patch`.

## Budowanie

1. Pobierz źródła Ladybirda w wersji 2026.52.1, nałóż łatkę (`git apply <majestic>/silnik/ladybird.patch`) i zbuduj cele `ladybird-*` według jego instrukcji. Dla wersji portable skonfiguruj go z `-DLADYBIRD_BASELINE_CPU_TARGET=ON`, inaczej silnik zadziała tylko na takim samym procesorze.
2. `cargo build --release`
3. Silnik obok `Majestic.exe`:

```
cargo run --manifest-path narzedzia/Cargo.toml -- zbierz <Build/release Ladybirda> <folder programu>/silnik
cargo run --manifest-path narzedzia/Cargo.toml -- silnik <źródła Ladybirda> <folder programu>/silnik
```

4. ZIP portable: polecenie `portable` tego samego narzędzia. Uruchomione bez argumentów wypisuje pomoc.

Biblioteki Ladybirda używane przez łącznik potrzebują przy budowaniu Pythona, tak jak sam Ladybird. Zmienna `LADYBIRD_PYTHON` wskazuje, którego. `silnik/protokol.txt` pilnuje zgodności: gdy nowa wersja Ladybirda zmieni używane wiadomości, budowanie zatrzyma się i pokaże, które.

Ścieżka programu powinna być krótka, bo Windows ucina ścieżki dłuższe niż 260 znaków. Dane użytkownika są w `%LOCALAPPDATA%\Majestic` (zmienna `MAJESTIC_DATA` wskazuje inny folder, też krótki). `MAJESTIC_SILNIK_EXE` wskazuje inny łącznik, a `MAJESTIC_LOG` plik dziennika silnika.

## Zakładki

Pasek zakładek jest pod adresem. To, co się nie mieści, rozwija przycisk z trzema kropkami. Prawy przycisk myszy na zakładce otwiera ją w nowej karcie, przesuwa na początek albo usuwa. Gwiazdka na końcu paska otwiera listę z wyszukiwaniem i importem: **Importuj z Edge** czyta ulubione i ich ikony z profilu Edge na tym komputerze, a **Importuj z pliku HTML** przyjmuje eksport z dowolnej przeglądarki.

## Import haseł z Edge

1. W Edge otwórz `edge://settings/autofill/passwords` i w menu przy liście wybierz eksport haseł.
2. W Majestic otwórz sejf (kłódka), kliknij **Importuj z Edge** i wskaż plik CSV.
3. Kliknij **Usuń plik CSV z jawnymi hasłami**.

Sejf jest zaszyfrowany kluczem konta Windows. Login wypełnia się po kliknięciu klucza na pasku i tylko na dokładnie tym samym adresie, dla którego został zapisany.

## Konto Majestic i Dysk Google

Kopia profilu jest szyfrowana Twoim hasłem (Argon2id, XChaCha20-Poly1305) i trafia do ukrytego folderu aplikacji na Twoim Dysku Google. Majestic nie widzi innych plików na Dysku. Potrzebny jest własny klient Google, raz:

1. Na https://console.cloud.google.com utwórz projekt i włącz **Google Drive API**.
2. W **Google Auth Platform** ustaw aplikację jako zewnętrzną i dodaj swój adres do użytkowników testowych.
3. Utwórz klienta OAuth typu **Aplikacja komputerowa** i pobierz plik JSON.
4. W Majestic: **Konto Majestic**, utwórz profil, **Wskaż plik JSON**, **Połącz z Google**.

W trybie testowym Google wygasza dostęp po 7 dniach i trzeba połączyć konto ponownie.

## Skróty

Ctrl+T nowa karta, Ctrl+Shift+N prywatna, Ctrl+W zamknij, Ctrl+Shift+T przywróć, Ctrl+Tab następna, Ctrl+1..9, Ctrl+L adres, Ctrl+D zakładka, Ctrl+H historia, Ctrl+J pobrane, Ctrl+Shift+O zakładki, Ctrl+Shift+B pasek zakładek, F5, F11.

## Licencje składników

[![Made with Slint](https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-light.svg)](https://slint.dev)

Slint (GPL-3.0 albo licencja Royalty-free z informacją o Slint), Ladybird (BSD-2-Clause, treść w `silnik/LICENCJA-Ladybird.txt`), adblock-rust (MPL-2.0), listy EasyList, uBlock Origin, Brave i polskie filtry (pobierane przy uruchomieniu, każda na swojej licencji).
