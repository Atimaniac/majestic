# Majestic

![Ekran startowy](zrzuty/1-start.png)

Przeglądarka dla Windows 11: interfejs w Rust i Slint, strony wyświetla Ladybird (tag 2026.52.1). Reklamy blokuje wbudowana w Ladybirda osłona `adblock-rust` z listami używanymi przez Brave. To prototyp, a Ladybird jest w wersji alfa.

## Jak to działa

`Majestic.exe` uruchamia `silnik/bin/majestic-silnik.exe` i rozmawia z nim wierszami JSON. Ten łącznik (`silnik/silnik.cpp`) jest interfejsem dla procesów Ladybirda, a strona ma własne okno wewnątrz okna Majestic. Awaria silnika nie zamyka przeglądarki.

## Budowanie

1. Pobierz źródła Ladybirda w wersji 2026.52.1 i nałóż łatkę: `git apply <majestic>/silnik/ladybird.patch`.
2. Ustaw zmienną `MAJESTIC_SILNIK` na folder `silnik` i zbuduj cel `majestic-silnik` oraz usługi `ladybird-*`.
3. `cargo build --release`
4. `python silnik/pakuj.py <Build/release Ladybirda> <folder programu>/silnik <llvm-readobj>` i skopiuj obok `Majestic.exe`.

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

Slint (GPL-3.0 albo licencja Royalty-free z informacją o Slint), Ladybird (BSD-2-Clause, treść w `silnik/LICENCJA-Ladybird.txt`), adblock-rust (MPL-2.0), listy EasyList, uBlock Origin, Brave i polskie filtry (pobierane przy uruchomieniu, każda na swojej licencji).
