// Łącznik Majestic z Ladybirdem: interfejs dla procesu Hub, sterowany z Rusta wierszami JSON (stdin i stdout).
// Wątki: główny prowadzi pętlę LibCore i rozmowę z Hubem, osobny ma okno strony, trzeci czyta polecenia.
#include "HubStubs.h"
#include <AK/Base64.h>
#include <AK/Hex.h>
#include <AK/JsonArray.h>
#include <AK/JsonObject.h>
#include <AK/JsonValue.h>
#include <Hub/HubClientEndpoint.h>
#include <Hub/HubServerEndpoint.h>
#include <LibCore/ConfigFile.h>
#include <LibCore/EventLoop.h>
#include <LibCore/Process.h>
#include <LibCore/System.h>
#include <LibGfx/Bitmap.h>
#include <LibGfx/SystemTheme.h>
#include <LibIPC/ConnectionToServer.h>
#include <LibIPC/Encoder.h>
#include <LibIPC/HandleBroker.h>
#include <LibIPC/Transport.h>
#include <LibMain/Main.h>
#include <LibGfx/SharedImageBuffer.h>
#include <LibURL/Parser.h>
#include <LibWebCommon/UIEvents/PhysicalKey.h>
#include <LibWebView/PageBackingStores.h>
#include <mutex>
#include <stdio.h>
#include <string>
#include <thread>
#include <vector>

#include <AK/Windows.h>
#include <commdlg.h>
#include <windowsx.h>

using namespace Web::UIEvents;

static HWND s_window;
static RefPtr<Core::WeakEventLoopReference> s_main;
static std::atomic<HCURSOR> s_cursor;
static constexpr u64 page_host = 1;

static void on_main(Function<void()> f) { (void)s_main->deferred_invoke(move(f)); }
static void on_window(Function<void()> f) { PostMessageW(s_window, WM_APP + 1, 0, reinterpret_cast<LPARAM>(new Function<void()>(move(f)))); }

// Obraz strony malowany bez karty graficznej. Kompozytor od razu używa swoich bitmap ponownie,
// więc okno maluje się z własnej kopii, do której trafiają tylko zmienione fragmenty.
class Screen {
public:
    void update(Gfx::Bitmap const& from, Gfx::IntSize size, Gfx::IntRect damage)
    {
        size = { min(size.width(), from.width()), min(size.height(), from.height()) };
        if (size.is_empty())
            return;
        {
            std::lock_guard l { m_lock };
            if (size != m_size) {
                if (!resize(size))
                    return;
                damage = { {}, size };
            }
            damage = damage.intersected({ {}, size });
            if (damage.is_empty())
                return;
            for (int y = damage.y(); y < damage.y() + damage.height(); ++y)
                memcpy(m_pixels + static_cast<size_t>(y) * size.width() + damage.x(), from.scanline_u8(y) + damage.x() * 4, static_cast<size_t>(damage.width()) * 4);
        }
        RECT r { damage.x(), damage.y(), damage.x() + damage.width(), damage.y() + damage.height() };
        InvalidateRect(s_window, &r, FALSE);
    }
    void paint(HDC dc, RECT const& r)
    {
        std::lock_guard l { m_lock };
        if (m_dc)
            BitBlt(dc, r.left, r.top, r.right - r.left, r.bottom - r.top, m_dc, r.left, r.top, SRCCOPY);
    }
    void clear()
    {
        std::lock_guard l { m_lock };
        release();
    }

private:
    bool resize(Gfx::IntSize size)
    {
        release();
        BITMAPINFO i = {};
        i.bmiHeader = { sizeof(BITMAPINFOHEADER), size.width(), -size.height(), 1, 32, BI_RGB, 0, 0, 0, 0, 0 };
        void* pixels = nullptr;
        m_bitmap = CreateDIBSection(nullptr, &i, DIB_RGB_COLORS, &pixels, nullptr, 0);
        if (!m_bitmap)
            return false;
        m_dc = CreateCompatibleDC(nullptr);
        m_before = SelectObject(m_dc, m_bitmap);
        m_pixels = static_cast<u32*>(pixels);
        m_size = size;
        return true;
    }
    void release()
    {
        if (m_dc) {
            SelectObject(m_dc, m_before);
            DeleteDC(m_dc);
            DeleteObject(m_bitmap);
        }
        m_dc = nullptr;
        m_bitmap = nullptr;
        m_pixels = nullptr;
        m_size = {};
    }
    std::mutex m_lock;
    HDC m_dc { nullptr };
    HBITMAP m_bitmap { nullptr };
    HGDIOBJ m_before { nullptr };
    u32* m_pixels { nullptr };
    Gfx::IntSize m_size;
};
static Screen s_screen;

static void emit(JsonObject const& o)
{
    static std::mutex m;
    auto s = o.serialized();
    std::lock_guard l { m };
    fwrite(s.bytes().data(), 1, s.bytes().size(), stdout);
    fputc('\n', stdout);
    fflush(stdout);
}
static std::wstring wide(StringView s)
{
    std::wstring w(MultiByteToWideChar(CP_UTF8, 0, s.characters_without_null_termination(), static_cast<int>(s.length()), nullptr, 0), 0);
    MultiByteToWideChar(CP_UTF8, 0, s.characters_without_null_termination(), static_cast<int>(s.length()), w.data(), static_cast<int>(w.size()));
    return w;
}
static ByteString narrow(wchar_t const* w, int n = -1)
{
    if (n < 0)
        n = static_cast<int>(wcslen(w));
    std::string s(WideCharToMultiByte(CP_UTF8, 0, w, n, nullptr, 0, nullptr, nullptr), 0);
    WideCharToMultiByte(CP_UTF8, 0, w, n, s.data(), static_cast<int>(s.size()), nullptr, nullptr);
    return ByteString { s.data(), s.size() };
}
static String utf8(StringView s) { return String::from_utf8_with_replacement_character(s); }

static StringView permission_label(Web::Permissions::PermissionName n)
{
    using enum Web::Permissions::PermissionName;
    switch (n) {
    case Microphone:
        return "mikrofon"sv;
    case Camera:
        return "kamera"sv;
    case Geolocation:
        return "lokalizacja"sv;
    case Notifications:
        return "powiadomienia"sv;
    default:
        return "dodatkowa funkcja przeglądarki"sv;
    }
}

// Okno z polami tekstowymi: prompt() ze strony i logowanie HTTP. Pusty wynik oznacza anulowanie.
struct Field { std::wstring label, value; bool secret; };
static Optional<std::vector<std::wstring>> ask(std::wstring const& text, std::vector<Field> const& fields)
{
    static int result;
    static auto back = CreateSolidBrush(RGB(15, 20, 34));
    static auto field = CreateSolidBrush(RGB(28, 34, 50));
    auto proc = [](HWND w, UINT m, WPARAM wp, LPARAM lp) -> LRESULT {
        if (m == WM_COMMAND && (LOWORD(wp) == IDOK || LOWORD(wp) == IDCANCEL)) {
            result = LOWORD(wp);
            return 0;
        }
        if (m == WM_CLOSE) {
            result = IDCANCEL;
            return 0;
        }
        if (m == WM_CTLCOLORSTATIC || m == WM_CTLCOLOREDIT || m == WM_CTLCOLORBTN) {
            auto dc = reinterpret_cast<HDC>(wp);
            SetTextColor(dc, RGB(232, 236, 244));
            SetBkColor(dc, m == WM_CTLCOLOREDIT ? RGB(28, 34, 50) : RGB(15, 20, 34));
            return reinterpret_cast<LRESULT>(m == WM_CTLCOLOREDIT ? field : back);
        }
        return DefWindowProcW(w, m, wp, lp);
    };
    auto root = GetAncestor(s_window, GA_ROOT);
    auto inst = GetModuleHandleW(nullptr);
    WNDCLASSW c = {};
    c.lpfnWndProc = proc;
    c.hInstance = inst;
    c.lpszClassName = L"MajesticAsk";
    c.hbrBackground = back;
    c.hCursor = LoadCursorW(nullptr, MAKEINTRESOURCEW(32512));
    RegisterClassW(&c);
    int dpi = static_cast<int>(GetDpiForWindow(root));
    auto px = [&](int v) { return MulDiv(v, dpi, 96); };
    auto font = CreateFontW(-px(14), 0, 0, 0, FW_NORMAL, 0, 0, 0, DEFAULT_CHARSET, 0, 0, CLEARTYPE_QUALITY, 0, L"Segoe UI");
    RECT t { 0, 0, px(380), 0 };
    auto dc = GetDC(root);
    auto old = SelectObject(dc, font);
    DrawTextW(dc, text.c_str(), -1, &t, DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX);
    SelectObject(dc, old);
    ReleaseDC(root, dc);
    int head = min(static_cast<int>(t.bottom), px(300));
    RECT r { 0, 0, px(420), px(20) + head + px(12) + px(56) * static_cast<int>(fields.size()) + px(52) };
    auto style = WS_POPUP | WS_CAPTION | WS_SYSMENU;
    AdjustWindowRectExForDpi(&r, style, FALSE, WS_EX_DLGMODALFRAME, dpi);
    RECT o;
    GetWindowRect(root, &o);
    int w = r.right - r.left, h = r.bottom - r.top;
    auto win = CreateWindowExW(WS_EX_DLGMODALFRAME, c.lpszClassName, L"Majestic", style, (o.left + o.right - w) / 2, (o.top + o.bottom - h) / 3, w, h, root, nullptr, inst, nullptr);
    if (!win) {
        DeleteObject(font);
        return {};
    }
    auto add = [&](wchar_t const* cls, wchar_t const* txt, DWORD st, int x, int y, int cw, int ch, int id) {
        auto e = CreateWindowExW(0, cls, txt, WS_CHILD | WS_VISIBLE | st, x, y, cw, ch, win, reinterpret_cast<HMENU>(static_cast<INT_PTR>(id)), inst, nullptr);
        SendMessageW(e, WM_SETFONT, reinterpret_cast<WPARAM>(font), TRUE);
        return e;
    };
    int y = px(20);
    add(L"STATIC", text.c_str(), SS_NOPREFIX, px(20), y, px(380), head, -1);
    y += head + px(12);
    std::vector<HWND> edits;
    for (auto const& f : fields) {
        add(L"STATIC", f.label.c_str(), SS_NOPREFIX, px(20), y, px(380), px(20), -1);
        edits.push_back(add(L"EDIT", f.value.c_str(), WS_TABSTOP | WS_BORDER | ES_AUTOHSCROLL | (f.secret ? ES_PASSWORD : 0), px(20), y + px(20), px(380), px(26), static_cast<int>(100 + edits.size())));
        y += px(56);
    }
    add(L"BUTTON", L"OK", WS_TABSTOP | BS_DEFPUSHBUTTON, px(200), y + px(4), px(95), px(30), IDOK);
    add(L"BUTTON", L"Anuluj", WS_TABSTOP, px(305), y + px(4), px(95), px(30), IDCANCEL);
    result = 0;
    EnableWindow(root, FALSE);
    ShowWindow(win, SW_SHOW);
    SetFocus(edits.front());
    SendMessageW(edits.front(), EM_SETSEL, 0, -1);
    MSG m;
    while (!result && IsWindow(root) && GetMessageW(&m, nullptr, 0, 0) > 0) {
        if (!IsDialogMessageW(win, &m)) {
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
    Optional<std::vector<std::wstring>> out;
    if (result == IDOK) {
        out = std::vector<std::wstring> {};
        for (auto e : edits) {
            std::wstring v(GetWindowTextLengthW(e) + 1, 0);
            v.resize(GetWindowTextW(e, v.data(), static_cast<int>(v.size())));
            out->push_back(move(v));
        }
    }
    EnableWindow(root, TRUE);
    DestroyWindow(win);
    DeleteObject(font);
    SetForegroundWindow(root);
    return out;
}
static Utf16String utf16(std::wstring const& s) { return Utf16String::from_utf8_with_replacement_character(narrow(s.c_str(), static_cast<int>(s.size()))); }

static std::wstring clipboard_text()
{
    std::wstring out;
    if (!OpenClipboard(nullptr))
        return out;
    if (auto h = GetClipboardData(CF_UNICODETEXT)) {
        if (auto const* p = static_cast<wchar_t const*>(GlobalLock(h))) {
            out = p;
            GlobalUnlock(h);
        }
    }
    CloseClipboard();
    return out;
}
static void set_clipboard(std::wstring const& w)
{
    if (!OpenClipboard(nullptr))
        return;
    EmptyClipboard();
    auto bytes = (w.size() + 1) * sizeof(wchar_t);
    if (auto h = GlobalAlloc(GMEM_MOVEABLE, bytes)) {
        memcpy(GlobalLock(h), w.c_str(), bytes);
        GlobalUnlock(h);
        SetClipboardData(CF_UNICODETEXT, h);
    }
    CloseClipboard();
}

class Stubs
    : public IPC::ConnectionToServer<HubClientEndpoint, HubServerEndpoint>
    , public HubClientEndpoint {
protected:
    explicit Stubs(NonnullOwnPtr<IPC::Transport> t)
        : IPC::ConnectionToServer<HubClientEndpoint, HubServerEndpoint>(*this, move(t))
    {
    }
    HUB_CLIENT_STUBS
};

class Engine final : public Stubs {
    C_OBJECT_ABSTRACT(Engine)
public:
    explicit Engine(NonnullOwnPtr<IPC::Transport> t)
        : Stubs(move(t))
    {
    }
    virtual void die() override
    {
        JsonObject o;
        o.set("e"sv, "end"sv);
        emit(o);
        Core::Process::terminate_immediately(1);
    }

    Core::AnonymousBuffer light, dark_theme;
    Gfx::IntSize size { 1200, 800 };
    double ratio { 1 };
    bool dark { false };
    u64 shown { 0 }, next_input { 1 };

    void command(JsonObject const&);
    void mouse(Web::MouseEvent e)
    {
        if (shown)
            async_view_enqueue_mouse_event(shown, next_input++, move(e));
    }
    void key(Web::KeyEvent e)
    {
        if (shown)
            async_view_enqueue_key_event(shown, next_input++, move(e));
    }
    void focus(bool on)
    {
        if (shown)
            async_view_set_has_system_focus(shown, on);
    }

private:
    static JsonObject event(StringView name, u64 view)
    {
        JsonObject o;
        o.set("e"sv, name);
        o.set("v"sv, view);
        return o;
    }
    void state(u64 view, Hub::ViewState const& s)
    {
        auto o = event("state"sv, view);
        o.set("url"sv, s.displayed_url.serialize());
        o.set("title"sv, s.title.to_utf8());
        o.set("loading"sv, s.is_loading);
        o.set("back"sv, s.can_navigate_back);
        o.set("fwd"sv, s.can_navigate_forward);
        o.set("audio"sv, s.plays_audio_indicator_visible);
        o.set("zoom"sv, s.zoom_level);
        o.set("blocked"sv, static_cast<u64>(s.content_blocking_snapshot.blocked_resources.size()));
        emit(o);
    }
    void download(Hub::DownloadState const& d)
    {
        auto o = event("download"sv, 0);
        o.set("id"sv, d.id);
        o.set("path"sv, utf8(d.destination));
        o.set("got"sv, d.downloaded_size);
        o.set("all"sv, d.total_size.value_or(0));
        using S = WebView::FileDownloader::DownloadStatus;
        o.set("st"sv, d.status == S::Completed ? 1 : (d.status == S::Canceled || d.status == S::Failed) ? 2 : 0);
        emit(o);
    }
    void open(URL::URL const& url, bool active, bool priv)
    {
        auto o = event("open"sv, 0);
        o.set("url"sv, url.serialize());
        o.set("active"sv, active);
        o.set("private"sv, priv);
        emit(o);
    }

    // Stan strony
    virtual void view_state_changed(u64 v, Hub::ViewState s) override { state(v, s); }
    virtual void view_title_change(u64 v, Utf16String t) override
    {
        auto o = event("title"sv, v);
        o.set("title"sv, t.to_utf8());
        emit(o);
    }
    virtual void view_url_change(u64 v, URL::URL u) override
    {
        auto o = event("url"sv, v);
        o.set("url"sv, u.serialize());
        emit(o);
    }
    virtual void view_load_start(u64 v) override { emit(event("start"sv, v)); }
    virtual void view_load_finish(u64 v, URL::URL) override { emit(event("done"sv, v)); }
    virtual void view_link_hover(u64 v, URL::URL u) override
    {
        auto o = event("hover"sv, v);
        o.set("url"sv, u.serialize());
        emit(o);
    }
    virtual void view_link_unhover(u64 v) override
    {
        auto o = event("hover"sv, v);
        o.set("url"sv, ""sv);
        emit(o);
    }
    virtual void view_favicon_change(u64 v, Optional<Gfx::ShareableBitmap> b, Optional<URL::URL>, Vector<URL::URL>) override
    {
        auto o = event("icon"sv, v);
        if (b.has_value() && b->is_valid()) {
            auto const& i = *b->bitmap();
            if (i.width() <= 256 && i.height() <= 256) {
                ByteBuffer px;
                for (int y = 0; y < i.height(); ++y) {
                    for (int x = 0; x < i.width(); ++x) {
                        auto c = i.get_pixel(x, y);
                        u8 q[4] = { c.red(), c.green(), c.blue(), c.alpha() };
                        px.append(q, 4);
                    }
                }
                o.set("w"sv, i.width());
                o.set("h"sv, i.height());
                o.set("px"sv, MUST(encode_base64(px)));
            }
        }
        emit(o);
    }
    virtual void view_content_blocking_change(u64 v, WebView::ContentBlockingSnapshot s) override
    {
        auto o = event("blocked"sv, v);
        o.set("n"sv, static_cast<u64>(s.blocked_resources.size()));
        emit(o);
    }
    virtual void view_web_content_crashed(u64 v, WebView::ViewImplementation::WebContentCrashReason) override { emit(event("crash"sv, v)); }
    virtual void view_did_present_frame_in_remote_layer(u64 v, Gfx::IntSize, double) override { emit(event("frame"sv, v)); }
    virtual void view_close(u64 v) override { emit(event("close"sv, v)); }
    virtual void view_activate_tab(u64 v) override { emit(event("activate"sv, v)); }
    virtual void view_activate_tab_and_window(u64 v) override { emit(event("activate"sv, v)); }
    virtual void view_fullscreen_window(u64 v) override
    {
        async_view_set_is_fullscreen(v, Web::ViewportIsFullscreen::Yes);
        auto o = event("full"sv, v);
        o.set("on"sv, true);
        emit(o);
    }
    virtual void view_exit_fullscreen_window(u64 v) override
    {
        async_view_set_is_fullscreen(v, Web::ViewportIsFullscreen::No);
        auto o = event("full"sv, v);
        o.set("on"sv, false);
        emit(o);
    }

    // Nowe karty
    virtual void view_open_new_view(u64 v, u64 n, Hub::ViewState s, Web::HTML::ActivateTab a, Web::HTML::WebViewHints) override
    {
        auto o = event("popup"sv, v);
        o.set("new"sv, n);
        o.set("active"sv, a == Web::HTML::ActivateTab::Yes);
        emit(o);
        async_view_set_system_theme(n, dark ? dark_theme : light);
        async_view_set_viewport(n, size.to_type<Web::DevicePixels>(), ratio);
        async_view_set_page_host(n, page_host);
        state(n, s);
    }
    virtual void app_open_view_in_new_tab(u64 n, Optional<u64> v, WebView::IsPrivate, Web::HTML::ActivateTab a) override
    {
        auto o = event("popup"sv, v.value_or(0));
        o.set("new"sv, n);
        o.set("active"sv, a == Web::HTML::ActivateTab::Yes);
        emit(o);
        async_view_set_viewport(n, size.to_type<Web::DevicePixels>(), ratio);
        async_view_set_page_host(n, page_host);
    }
    virtual void app_open_url_in_new_tab(URL::URL u, Web::HTML::ActivateTab a, Optional<u64>, WebView::IsPrivate p) override { open(u, a == Web::HTML::ActivateTab::Yes, p == WebView::IsPrivate::Yes); }
    virtual void app_open_url_in_new_window(URL::URL u, WebView::IsPrivate p) override { open(u, true, p == WebView::IsPrivate::Yes); }
    virtual void app_open_navigation_in_new_tab(Web::HTML::PreparedNavigationDescriptor n, Web::HTML::ActivateTab a, Optional<u64>, WebView::IsPrivate p) override { open(n.url, a == Web::HTML::ActivateTab::Yes, p == WebView::IsPrivate::Yes); }
    virtual void app_open_navigation_in_new_window(Web::HTML::PreparedNavigationDescriptor n, WebView::IsPrivate p) override { open(n.url, true, p == WebView::IsPrivate::Yes); }
    virtual void app_open_urls_in_new_tabs(Vector<URL::URL> l) override
    {
        for (auto const& u : l)
            open(u, true, false);
    }

    // Obraz bez karty graficznej: kompozytor oddaje klatki w bitmapach. Każdą trzeba zwrócić, inaczej strona stanie.
    HashMap<u64, NonnullOwnPtr<WebView::PageBackingStores>> m_stores;
    WebView::PageBackingStores& stores(u64 v)
    {
        return *m_stores.ensure(v, [] { return make<WebView::PageBackingStores>(); });
    }
    virtual void view_install_backing_stores(u64 v, u64 page, Vector<i32> ids, Vector<Gfx::SharedImage> images) override
    {
        if (ids.is_empty())
            return;
        auto front = ids.first();
        if (stores(v).install(move(ids), move(images)).is_error())
            async_release_backing_store(page, front);
    }
    virtual void view_add_backing_stores(u64 v, Vector<i32> ids, Vector<Gfx::SharedImage> images) override { (void)stores(v).add(move(ids), move(images)); }
    virtual void view_retire_backing_stores(u64 v, Vector<i32> ids) override { stores(v).retire(ids); }
    virtual void view_present_backing_store(u64 v, u64 page, i32 id, Gfx::IntSize size, double dpr) override
    {
        async_release_backing_store(page, stores(v).present(id, size, dpr).bitmap_id_to_release);
    }
    virtual void view_accept_presented_backing_store(u64 v, i32, Gfx::IntRect damage) override { draw(v, damage); }
    virtual void view_keep_front_backing_store_as_backup(u64 v) override { stores(v).keep_front_as_backup(); }
    virtual void view_clear_backup_backing_store(u64 v) override { stores(v).clear_backup(); }
    virtual void view_clear_backing_stores(u64 v) override { stores(v).clear(); }
    void draw(u64 v, Gfx::IntRect damage)
    {
        if (v != shown)
            return;
        auto s = m_stores.get(v);
        if (!s.has_value())
            return;
        auto f = (*s)->displayed_frame();
        if (!f.has_value() || !f->shared_image_buffer)
            return;
        if (auto b = f->shared_image_buffer->bitmap_if_present())
            s_screen.update(*b, f->size, damage);
    }

    // Obraz strony: kompozytor daje własne okno, które wkładamy do naszego.
    virtual void page_host_set_remote_layer(u64, Compositing::RemoteLayerHostHandle h) override
    {
        auto o = event("layer"sv, 0);
        o.set("ok"sv, h.kind == Compositing::RemoteLayerHostKind::Win32ChildWindow);
        emit(o);
        if (h.kind != Compositing::RemoteLayerHostKind::Win32ChildWindow)
            return;
        s_screen.clear();
        auto child = reinterpret_cast<HWND>(static_cast<uintptr_t>(h.id));
        on_window([child] {
            SetParent(child, s_window);
            SetWindowPos(child, HWND_BOTTOM, 0, 0, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOCOPYBITS);
        });
    }
    virtual void view_cursor_change(u64 v, Gfx::Cursor c) override
    {
        if (v != shown)
            return;
        auto id = IDC_ARROW;
        bool hidden = false;
        if (auto const* s = c.get_pointer<Gfx::StandardCursor>()) {
            using C = Gfx::StandardCursor;
            switch (*s) {
            case C::Hidden: hidden = true; break;
            case C::Crosshair: case C::Eyedropper: case C::ZoomIn: case C::ZoomOut: id = IDC_CROSS; break;
            case C::IBeam: id = IDC_IBEAM; break;
            case C::ResizeHorizontal: case C::ResizeColumn: id = IDC_SIZEWE; break;
            case C::ResizeVertical: case C::ResizeRow: id = IDC_SIZENS; break;
            case C::ResizeDiagonalTLBR: id = IDC_SIZENWSE; break;
            case C::ResizeDiagonalBLTR: id = IDC_SIZENESW; break;
            case C::Hand: case C::OpenHand: case C::Drag: case C::DragCopy: case C::DragLink: id = IDC_HAND; break;
            case C::Help: id = IDC_HELP; break;
            case C::Move: id = IDC_SIZEALL; break;
            case C::Wait: id = IDC_WAIT; break;
            case C::Progress: id = IDC_APPSTARTING; break;
            case C::Disallowed: id = IDC_NO; break;
            default: break;
            }
        }
        s_cursor = hidden ? nullptr : LoadCursorW(nullptr, reinterpret_cast<LPCWSTR>(id));
        on_window([] {
            POINT p;
            GetCursorPos(&p);
            if (WindowFromPoint(p) == s_window)
                SetCursor(s_cursor);
        });
    }

    // Wejście, którego strona nie obsłużyła
    virtual void view_finish_handling_key_event(u64 v, u64, Web::KeyEvent e) override
    {
        if (e.type != Web::KeyEvent::Type::KeyDown || (e.modifiers & ~Mod_Keypad) != Mod_Ctrl)
            return;
        switch (e.key) {
        case Key_C: async_view_copy_selection(v); break;
        case Key_X: async_view_cut_selection(v); break;
        case Key_V: async_view_paste(v, Web::Clipboard::PasteMode::AllMimeTypes); break;
        case Key_A: async_view_select_all(v); break;
        case Key_Z: async_view_undo(v); break;
        case Key_Y: async_view_redo(v); break;
        case Key_Equal: case Key_Plus: async_view_zoom_in(v); break;
        case Key_Minus: async_view_zoom_out(v); break;
        case Key_0: async_view_reset_zoom(v); break;
        default: break;
        }
    }
    virtual void view_finish_handling_mouse_event(u64 v, u64, Web::MouseEvent e, Web::EventResult r) override
    {
        if (r == Web::EventResult::Handled || r == Web::EventResult::Cancelled)
            return;
        if (e.type == Web::MouseEvent::Type::MouseWheel && (e.modifiers & Mod_Ctrl)) {
            if (e.wheel_delta_y < 0)
                async_view_zoom_in(v);
            else
                async_view_zoom_out(v);
        }
        if (e.type == Web::MouseEvent::Type::MouseUp && (e.button == MouseButton::Backward || e.button == MouseButton::Forward))
            async_view_traverse_the_history_by_delta(v, e.button == MouseButton::Backward ? -1 : 1);
    }

    // Schowek
    virtual void app_set_clipboard_text(String t, WebView::Application::ClipboardType k) override
    {
        if (k == WebView::Application::ClipboardType::Text)
            set_clipboard(wide(t));
    }
    virtual void app_insert_clipboard_item(Web::Clipboard::SystemClipboardItem i) override
    {
        for (auto const& r : i.system_clipboard_representations)
            if (auto const* s = r.data.get_pointer<ByteString>(); s && r.name == "text/plain"sv)
                set_clipboard(wide(*s));
    }
    virtual void app_read_clipboard_text(u64 id, WebView::Application::ClipboardType) override { async_answer_clipboard_text(id, Utf16String::from_utf8(utf8(narrow(clipboard_text().c_str())))); }
    virtual void app_read_clipboard_item(u64 id) override
    {
        Web::Clipboard::SystemClipboardItem i;
        i.system_clipboard_representations.append({ "text/plain"_string, narrow(clipboard_text().c_str()) });
        async_answer_clipboard_item(id, move(i));
    }

    // Pobieranie
    virtual void app_ask_user_for_download_path(u64 id, ByteString file) override
    {
        wchar_t dir[MAX_PATH];
        ExpandEnvironmentStringsW(L"%USERPROFILE%\\Downloads\\", dir, MAX_PATH);
        auto name = wide(LexicalPath::basename(file));
        for (auto& c : name)
            if (c < 32 || wcschr(L"<>:\"/\\|?*", c))
                c = '_';
        if (name.empty())
            name = L"pobrane";
        auto dot = name.find_last_of('.');
        auto stem = name.substr(0, dot), ext = dot == std::wstring::npos ? L"" : name.substr(dot);
        auto path = std::wstring(dir) + name;
        for (int n = 1; GetFileAttributesW(path.c_str()) != INVALID_FILE_ATTRIBUTES && n < 1000; ++n)
            path = std::wstring(dir) + stem + L" (" + std::to_wstring(n) + L")" + ext;
        async_answer_download_path(id, narrow(path.c_str()));
    }
    virtual void download_added(Hub::DownloadState d) override { download(d); }
    virtual void download_updated(Hub::DownloadState d) override { download(d); }

    // Okna dialogowe. Każde pytanie strony musi dostać odpowiedź, inaczej strona stanie.
    static int box(std::wstring const& t, UINT k) { return MessageBoxW(GetAncestor(s_window, GA_ROOT), t.c_str(), L"Majestic", k); }
    virtual void view_request_alert(u64 v, Utf16String m) override
    {
        on_window([this, v, t = wide(m.to_utf8())] { box(t, MB_OK); on_main([this, v] { async_view_alert_closed(v); }); });
    }
    virtual void view_request_confirm(u64 v, Utf16String m) override
    {
        on_window([this, v, t = wide(m.to_utf8())] { bool ok = box(t, MB_OKCANCEL | MB_ICONQUESTION) == IDOK; on_main([this, v, ok] { async_view_confirm_closed(v, ok); }); });
    }
    virtual void view_request_prompt(u64 v, Utf16String text, Utf16String value) override
    {
        on_window([this, v, t = wide(text.to_utf8()), d = wide(value.to_utf8())] {
            auto r = ask(t, { { L"Odpowiedź:", d, false } });
            on_main([this, v, r] { async_view_prompt_closed(v, r.has_value() ? Optional<Utf16String> { utf16(r->at(0)) } : Optional<Utf16String> {}); });
        });
    }
    virtual void view_request_before_unload(u64 v, u64 a, String) override
    {
        on_window([this, v, a] { bool ok = box(L"Opuścić stronę? Niezapisane zmiany przepadną.", MB_OKCANCEL | MB_ICONQUESTION) == IDOK; on_main([this, v, a, ok] { async_view_answer(v, a, ok); }); });
    }
    virtual void view_request_paste_confirmation(u64 v, u64 a) override
    {
        on_window([this, v, a] { bool ok = box(L"Strona chce odczytać schowek. Pozwolić?", MB_YESNO | MB_ICONQUESTION) == IDYES; on_main([this, v, a, ok] { async_view_answer(v, a, ok); }); });
    }
    virtual void view_request_external_url_confirmation(u64 v, u64 a, URL::URL, URL::Origin, String) override { async_view_answer(v, a, false); }
    virtual void view_request_permission(u64 v, u64 a, WebView::PermissionPromptRequest r) override
    {
        auto t = wide(MUST(String::formatted("Strona {} prosi o uprawnienie: {}.\n\nPozwolić tym razem?", r.top_level_origin.serialize(), permission_label(r.name))));
        on_window([this, v, a, t] { bool ok = box(t, MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2) == IDYES; on_main([this, v, a, ok] { async_view_answer_permission_request(v, a, ok ? Web::Permissions::PromptOutcome::AllowOnce : Web::Permissions::PromptOutcome::Dismissed); }); });
    }
    virtual void view_request_passkey_choice(u64 v, u64 a, WebView::PasskeyChoiceKind, String, Vector<Utf16String>) override { async_view_answer_passkey_choice(v, a, {}); }
    virtual void view_request_security_key_prompt(u64 v, u64 a, WebView::SecurityKeyPromptKind, String, ByteBuffer) override { async_view_answer(v, a, false); }
    virtual void view_request_pin(u64 v, u64 a, WebView::PinPromptReason, String) override { async_view_answer_pin(v, a, {}); }
    virtual void view_request_authentication(u64 v, u64 a, URL::URL url, bool) override
    {
        auto t = wide(MUST(String::formatted("Strona {} prosi o login i hasło.", url.origin().serialize())));
        on_window([this, v, a, t] {
            auto r = ask(t, { { L"Login:", L"", false }, { L"Hasło:", L"", true } });
            on_main([this, v, a, r] { async_view_authentication_closed(v, a, r.has_value() ? Optional<Utf16String> { utf16(r->at(0)) } : Optional<Utf16String> {}, r.has_value() ? utf16(r->at(1)) : Utf16String {}); });
        });
    }
    virtual void view_request_date_picker(u64 v, u64 p, Utf16String, Utf16String, Utf16String, Utf16String) override { async_view_date_picker_closed(v, p, {}); }
    virtual void view_request_color_picker(u64 v, u64 p, Color) override { async_view_color_picker_update(v, p, {}, Web::HTML::ColorPickerUpdateState::Closed); }
    virtual void external_url_resolve_handler(u64 r, URL::URL) override { async_external_url_handler_resolved(r, {}, String {}, false); }
    virtual void app_display_error_dialog(String m) override
    {
        auto o = event("note"sv, 0);
        o.set("text"sv, m);
        emit(o);
    }
    virtual void view_request_file_picker(u64 v, u64 p, Web::HTML::FileFilter, Web::HTML::AllowMultipleFiles) override
    {
        on_window([this, v, p] {
            wchar_t path[4096] = {};
            OPENFILENAMEW o = {};
            o.lStructSize = sizeof(o);
            o.hwndOwner = GetAncestor(s_window, GA_ROOT);
            o.lpstrFile = path;
            o.nMaxFile = 4096;
            o.Flags = OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR | OFN_EXPLORER;
            auto ok = GetOpenFileNameW(&o);
            on_main([this, v, p, f = ok ? narrow(path) : ByteString {}] {
                Vector<Web::HTML::SelectedFile> l;
                if (!f.is_empty()) {
                    if (auto h = Core::File::open(f, Core::File::OpenMode::Read); !h.is_error())
                        l.empend(Utf16String::from_utf8(utf8(LexicalPath::basename(f))), IPC::File::adopt_file(h.release_value()));
                }
                async_view_file_picker_closed(v, p, move(l));
            });
        });
    }
    virtual void view_request_select_dropdown(u64 v, u64 r, Gfx::IntRect rect, float, Vector<Web::HTML::SelectItem> items) override
    {
        // Podpowiedzi do pola tekstowego zabierałyby klawiaturę w trakcie pisania.
        if (items.is_empty() || items.first().has<Web::HTML::DataListSuggestion>()) {
            async_view_select_dropdown_closed(v, r, {});
            return;
        }
        struct Row { std::wstring text; u32 id; UINT flags; };
        std::vector<Row> rows;
        auto option = [&](Web::HTML::SelectItemOption const& i, bool nested) {
            rows.push_back({ (nested ? L"    " : L"") + wide(i.label.to_utf8()), i.id, static_cast<UINT>(MF_STRING | (i.disabled ? MF_GRAYED : 0) | (i.selected ? MF_CHECKED : 0)) });
        };
        for (auto const& i : items) {
            i.visit(
                [&](Web::HTML::SelectItemOption const& o) { option(o, false); },
                [&](Web::HTML::SelectItemOptionGroup const& g) {
                    rows.push_back({ wide(g.label.to_utf8()), 0, MF_STRING | MF_GRAYED });
                    for (auto const& o : g.items)
                        option(o, true);
                },
                [&](Web::HTML::SelectItemSeparator const&) { rows.push_back({ L"", 0, MF_SEPARATOR }); },
                [&](Web::HTML::DataListSuggestion const& d) { rows.push_back({ wide(d.value.to_utf8()), d.id, MF_STRING }); });
        }
        on_window([this, v, r, rect, rows = move(rows)] {
            auto m = CreatePopupMenu();
            for (size_t i = 0; i < rows.size(); ++i)
                AppendMenuW(m, rows[i].flags, i + 1, rows[i].text.c_str());
            POINT p { rect.x(), rect.y() + rect.height() };
            ClientToScreen(s_window, &p);
            auto n = TrackPopupMenu(m, TPM_RETURNCMD | TPM_NONOTIFY, p.x, p.y, 0, s_window, nullptr);
            DestroyMenu(m);
            Optional<u32> id;
            if (n > 0)
                id = rows[n - 1].id;
            on_main([this, v, r, id] { async_view_select_dropdown_closed(v, r, id); });
        });
    }
    virtual void view_request_context_menu(u64 v, WebView::ContextMenuRequest r) override
    {
        enum { Back = 1, Fwd, Reload, OpenTab, CopyLink, OpenImage, SaveImage, CopyImage, Undo, Cut, Copy, Paste, All };
        std::vector<std::pair<int, wchar_t const*>> l;
        ByteString link, image;
        if (r.link_navigation.has_value()) {
            link = r.link_navigation->url.serialize().to_byte_string();
            l.insert(l.end(), { { OpenTab, L"Otwórz w nowej karcie" }, { CopyLink, L"Kopiuj adres linku" }, { 0, nullptr } });
        }
        if (r.kind == WebView::ContextMenuKind::Image && r.navigation.has_value()) {
            image = r.navigation->url.serialize().to_byte_string();
            l.insert(l.end(), { { OpenImage, L"Otwórz obraz w nowej karcie" }, { SaveImage, L"Zapisz obraz" }, { 0, nullptr } });
        }
        if (r.is_editable)
            l.insert(l.end(), { { Undo, L"Cofnij" }, { Cut, L"Wytnij" }, { Copy, L"Kopiuj" }, { Paste, L"Wklej" } });
        else if (r.selected_text.has_value())
            l.push_back({ Copy, L"Kopiuj" });
        else
            l.insert(l.end(), { { Back, L"Wstecz" }, { Fwd, L"Dalej" }, { Reload, L"Odśwież" } });
        l.push_back({ All, L"Zaznacz wszystko" });
        on_window([this, v, l, link, image, at = r.widget_position] {
            auto m = CreatePopupMenu();
            for (auto const& [id, t] : l)
                AppendMenuW(m, t ? MF_STRING : MF_SEPARATOR, id, t);
            POINT p { at.x(), at.y() };
            ClientToScreen(s_window, &p);
            auto n = TrackPopupMenu(m, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, p.x, p.y, 0, s_window, nullptr);
            DestroyMenu(m);
            on_main([this, v, n, link, image] {
                auto url = [](ByteString const& s) { return URL::Parser::basic_parse(s); };
                switch (n) {
                case Back: async_view_traverse_the_history_by_delta(v, -1); break;
                case Fwd: async_view_traverse_the_history_by_delta(v, 1); break;
                case Reload: async_view_reload(v, WebView::BypassCache::No); break;
                case OpenTab: if (auto u = url(link); u.has_value()) async_view_open_url_in_new_tab(v, *u, Web::HTML::ActivateTab::No); break;
                case CopyLink: set_clipboard(wide(link)); break;
                case OpenImage: if (auto u = url(image); u.has_value()) async_view_open_url_in_new_tab(v, *u, Web::HTML::ActivateTab::Yes); break;
                case SaveImage: if (auto u = url(image); u.has_value()) async_view_download_url(v, *u, false, {}); break;
                case Undo: async_view_undo(v); break;
                case Cut: async_view_cut_selection(v); break;
                case Copy: async_view_copy_selection(v); break;
                case Paste: async_view_paste(v, Web::Clipboard::PasteMode::AllMimeTypes); break;
                case All: async_view_select_all(v); break;
                default: break;
                }
            });
        });
    }
};

static RefPtr<Engine> s_engine;

void Engine::command(JsonObject const& o)
{
    auto c = o.get_string("c"sv).map([](auto const& s) { return s.to_byte_string(); }).value_or({});
    auto v = o.get_u64("v"sv).value_or(0);
    auto url = [&]() -> Optional<URL::URL> {
        auto s = o.get_string("url"sv);
        return s.has_value() ? URL::Parser::basic_parse(*s) : Optional<URL::URL> {};
    };
    if (c == "new") {
        auto p = o.get_bool("private"sv).value_or(false);
        auto r = create_view({
            .is_private = p ? WebView::IsPrivate::Yes : WebView::IsPrivate::No,
            .device_pixel_ratio = ratio,
            .maximum_frames_per_second = o.get_double_with_precision_loss("hz"sv).value_or(60),
            .display_id = {},
            .high_dynamic_range_headroom = {},
            .system_theme = dark ? dark_theme : light,
            .screen_rects = {},
            .owner_view_id = {},
            .page_host_id = page_host,
            .websites_prefer_dark = dark,
            .is_tab = true,
        });
        auto id = r.view_id();
        auto e = event("new"sv, id);
        e.set("tab"sv, o.get_i32("tab"sv).value_or(0));
        emit(e);
        if (!id)
            return;
        async_view_set_viewport(id, size.to_type<Web::DevicePixels>(), ratio);
        if (auto u = url(); u.has_value())
            async_view_load(id, *u, Web::Bindings::NavigationHistoryBehavior::Auto);
    } else if (c == "load") {
        if (auto u = url(); u.has_value())
            async_view_load(v, *u, Web::Bindings::NavigationHistoryBehavior::Auto);
    } else if (c == "show") {
        if (shown && shown != v) {
            async_view_set_has_system_focus(shown, false);
            async_view_set_current_tab_of_window(shown, false);
            async_view_set_system_visibility_state(shown, Web::HTML::VisibilityState::Hidden);
        }
        shown = v;
        if (v) {
            async_view_set_viewport(v, size.to_type<Web::DevicePixels>(), ratio);
            async_view_set_current_tab_of_window(v, true);
            async_view_set_system_visibility_state(v, Web::HTML::VisibilityState::Visible);
            async_view_set_wants_frame_notifications(v, false);
            async_page_host_show_view(page_host, v);
            async_active_view_changed(v);
            draw(v, { {}, size });
        } else {
            async_page_host_show_view(page_host, {});
        }
        on_window([on = v != 0] { ShowWindow(s_window, on ? SW_SHOWNA : SW_HIDE); });
    } else if (c == "rect") {
        auto x = o.get_i32("x"sv).value_or(0), y = o.get_i32("y"sv).value_or(0);
        size = { max(1, o.get_i32("w"sv).value_or(1)), max(1, o.get_i32("h"sv).value_or(1)) };
        ratio = o.get_double_with_precision_loss("dpr"sv).value_or(1);
        on_window([x, y, s = size] { SetWindowPos(s_window, HWND_TOP, x, y, s.width(), s.height(), SWP_NOACTIVATE); });
        if (shown)
            async_view_set_viewport(shown, size.to_type<Web::DevicePixels>(), ratio);
    } else if (c == "dark") {
        dark = o.get_bool("on"sv).value_or(false);
        if (v)
            async_view_set_system_theme(v, dark ? dark_theme : light);
    } else if (c == "focus") {
        on_window([] { SetFocus(s_window); });
    } else if (c == "reload") {
        async_view_reload(v, o.get_bool("hard"sv).value_or(false) ? WebView::BypassCache::Yes : WebView::BypassCache::No);
    } else if (c == "stop") {
        async_view_stop_loading(v);
    } else if (c == "go") {
        async_view_traverse_the_history_by_delta(v, o.get_i32("n"sv).value_or(0));
    } else if (c == "zoom") {
        auto n = o.get_i32("n"sv).value_or(0);
        n > 0 ? async_view_zoom_in(v) : n < 0 ? async_view_zoom_out(v) : async_view_reset_zoom(v);
    } else if (c == "unfull") {
        async_view_exit_fullscreen(v);
    } else if (c == "js") {
        // Obsługę „majestic-js” dodaje do Huba ladybird.patch.
        async_view_debug_request(v, "majestic-js"sv, o.get_string("js"sv).value().to_byte_string());
    } else if (c == "set") {
        static u64 change = 1;
        async_update_settings(change++, o.get_object("s"sv)->serialized().to_byte_string());
    } else if (c == "dl-stop") {
        async_cancel_download(v);
    } else if (c == "destroy") {
        if (shown == v) {
            shown = 0;
            async_page_host_show_view(page_host, {});
        }
        async_destroy_view(v);
        m_stores.remove(v);
    } else if (c == "pids") {
        JsonArray a;
        for (auto const& p : process_snapshots())
            a.must_append(p.pid);
        a.must_append(static_cast<i32>(GetCurrentProcessId()));
        auto e = event("pids"sv, 0);
        e.set("p"sv, move(a));
        emit(e);
    } else if (c == "quit") {
        Core::EventLoop::current().quit(0);
    }
}

static KeyModifier modifiers()
{
    auto down = [](int k) { return GetKeyState(k) < 0; };
    auto m = Mod_None;
    if (down(VK_CONTROL)) m |= Mod_Ctrl;
    if (down(VK_SHIFT)) m |= Mod_Shift;
    if (down(VK_MENU)) m |= Mod_Alt;
    if (down(VK_LWIN) || down(VK_RWIN)) m |= Mod_Super;
    return m;
}
static KeyCode key_code(WPARAM vk, bool extended)
{
    if ((vk >= 'A' && vk <= 'Z') || (vk >= '0' && vk <= '9'))
        return static_cast<KeyCode>(vk);
    if (vk >= VK_F1 && vk <= VK_F12)
        return static_cast<KeyCode>(Key_F1 + (vk - VK_F1));
    if (vk >= VK_NUMPAD0 && vk <= VK_NUMPAD9)
        return static_cast<KeyCode>('0' + (vk - VK_NUMPAD0));
    switch (vk) {
    case VK_BACK: return Key_Backspace;
    case VK_TAB: return Key_Tab;
    case VK_RETURN: return Key_Return;
    case VK_SHIFT: return Key_LeftShift;
    case VK_CONTROL: return extended ? Key_RightControl : Key_LeftControl;
    case VK_MENU: return extended ? Key_RightAlt : Key_LeftAlt;
    case VK_PAUSE: return Key_PauseBreak;
    case VK_CAPITAL: return Key_CapsLock;
    case VK_ESCAPE: return Key_Escape;
    case VK_SPACE: return Key_Space;
    case VK_PRIOR: return Key_PageUp;
    case VK_NEXT: return Key_PageDown;
    case VK_END: return Key_End;
    case VK_HOME: return Key_Home;
    case VK_LEFT: return Key_Left;
    case VK_UP: return Key_Up;
    case VK_RIGHT: return Key_Right;
    case VK_DOWN: return Key_Down;
    case VK_INSERT: return Key_Insert;
    case VK_DELETE: return Key_Delete;
    case VK_NUMLOCK: return Key_NumLock;
    case VK_SCROLL: return Key_ScrollLock;
    case VK_LWIN: return Key_LeftSuper;
    case VK_RWIN: return Key_RightSuper;
    default: break;
    }
    auto c = MapVirtualKeyW(static_cast<UINT>(vk), MAPVK_VK_TO_CHAR) & 0x7fff;
    return c ? code_point_to_key_code(c) : Key_Invalid;
}
// Skróty przeglądarki: nie trafiają do strony, bo o nich decyduje Majestic.
static bool is_browser_shortcut(WPARAM k, KeyModifier m)
{
    bool ctrl = m & Mod_Ctrl, shift = m & Mod_Shift, alt = m & Mod_Alt;
    if (k == VK_F5 || k == VK_F11)
        return !alt;
    if (alt && !ctrl)
        return k == VK_LEFT || k == VK_RIGHT || k == 'D';
    if (!ctrl || alt)
        return false;
    if (shift)
        return k == 'N' || k == 'T' || k == VK_TAB || k == 'R' || k == 'B' || k == 'O';
    return k == VK_TAB || (k >= '1' && k <= '9') || (k < 128 && k && strchr("TWLDHJRN", static_cast<int>(k)));
}

static void send_key(HWND w, UINT msg, WPARAM vk, LPARAM lp)
{
    bool down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
    auto m = modifiers();
    std::wstring text;
    MSG c;
    while (down && (PeekMessageW(&c, w, WM_CHAR, WM_DEADCHAR, PM_REMOVE) || PeekMessageW(&c, w, WM_SYSCHAR, WM_SYSDEADCHAR, PM_REMOVE))) {
        if (c.message == WM_CHAR)
            text.push_back(static_cast<wchar_t>(c.wParam));
    }
    bool typed = !text.empty() && (text[0] >= 32 || text[0] == '\r' || text[0] == '\t') && text[0] != 127;
    // AltGr to Ctrl+Alt: znak z niego jest zwykłym tekstem, nie skrótem.
    if (typed && (m & Mod_Ctrl) && (m & Mod_Alt))
        m = static_cast<KeyModifier>(m & ~(Mod_Ctrl | Mod_Alt));
    if (down && is_browser_shortcut(vk, m)) {
        JsonObject o;
        o.set("e"sv, "key"sv);
        o.set("vk"sv, static_cast<u32>(vk));
        o.set("ctrl"sv, (m & Mod_Ctrl) != 0);
        o.set("shift"sv, (m & Mod_Shift) != 0);
        o.set("alt"sv, (m & Mod_Alt) != 0);
        emit(o);
        return;
    }
    u32 cp = 0;
    if (typed) {
        cp = text[0] == '\r' ? '\n' : text[0];
        if (text.size() > 1 && IS_SURROGATE_PAIR(text[0], text[1]))
            cp = 0x10000 + ((text[0] - 0xd800) << 10) + (text[1] - 0xdc00);
    }
    Web::KeyEvent e { .type = down ? Web::KeyEvent::Type::KeyDown : Web::KeyEvent::Type::KeyUp };
    e.key = key_code(vk, lp & (1 << 24));
    e.modifiers = m;
    e.code_point = cp;
    e.repeat = down && (lp & (1 << 30));
    e.should_insert_text = typed && !(m & Mod_Ctrl);
    e.physical_key = physical_key_from_scan_code((lp >> 16) & 0xff);
    if (auto u = MapVirtualKeyW(static_cast<UINT>(vk), MAPVK_VK_TO_CHAR) & 0x7fff)
        e.unmodified_key = code_point_to_key_code(towlower(static_cast<wint_t>(u)));
    on_main([e = move(e)]() mutable { s_engine->key(move(e)); });
}
static void send_mouse(Web::MouseEvent::Type type, POINT client, MouseButton button, WPARAM wp, int clicks = 0, double dx = 0, double dy = 0)
{
    POINT s = client;
    ClientToScreen(s_window, &s);
    auto buttons = MouseButton::None;
    if (wp & MK_LBUTTON) buttons |= MouseButton::Primary;
    if (wp & MK_RBUTTON) buttons |= MouseButton::Secondary;
    if (wp & MK_MBUTTON) buttons |= MouseButton::Middle;
    if (wp & MK_XBUTTON1) buttons |= MouseButton::Backward;
    if (wp & MK_XBUTTON2) buttons |= MouseButton::Forward;
    Web::MouseEvent e { .type = type };
    e.position = Gfx::IntPoint { client.x, client.y }.to_type<Web::DevicePixels>();
    e.screen_position = Gfx::IntPoint { s.x, s.y }.to_type<Web::DevicePixels>();
    e.button = button;
    e.buttons = buttons;
    e.modifiers = modifiers();
    // Jeden ząbek kółka to 120 jednostek i trzy wiersze po 40 pikseli.
    e.wheel_delta_x = dx;
    e.wheel_delta_y = dy;
    e.wheel_tick_120ths_x = dx;
    e.wheel_tick_120ths_y = dy;
    e.click_count = clicks;
    on_main([e = move(e)]() mutable { s_engine->mouse(move(e)); });
}

static LRESULT CALLBACK window_proc(HWND w, UINT msg, WPARAM wp, LPARAM lp)
{
    using T = Web::MouseEvent::Type;
    static bool tracking;
    static int clicks;
    static DWORD last_time;
    static POINT last_at;
    static MouseButton last_button;
    POINT p { GET_X_LPARAM(lp), GET_Y_LPARAM(lp) };
    auto press = [&](MouseButton b) {
        auto now = GetMessageTime();
        auto near_last = abs(p.x - last_at.x) <= GetSystemMetrics(SM_CXDOUBLECLK) && abs(p.y - last_at.y) <= GetSystemMetrics(SM_CYDOUBLECLK);
        clicks = b == last_button && near_last && now - last_time <= GetDoubleClickTime() ? clicks + 1 : 1;
        last_time = now;
        last_at = p;
        last_button = b;
        SetFocus(w);
        SetCapture(w);
        send_mouse(T::MouseDown, p, b, wp, clicks);
    };
    auto release = [&](MouseButton b) {
        if (!(wp & (MK_LBUTTON | MK_RBUTTON | MK_MBUTTON | MK_XBUTTON1 | MK_XBUTTON2)))
            ReleaseCapture();
        send_mouse(T::MouseUp, p, b, wp, clicks);
    };
    auto extra = [&] { return HIWORD(wp) == XBUTTON1 ? MouseButton::Backward : MouseButton::Forward; };
    switch (msg) {
    case WM_APP + 1: {
        auto* f = reinterpret_cast<Function<void()>*>(lp);
        (*f)();
        delete f;
        return 0;
    }
    case WM_MOUSEMOVE:
        if (!tracking) {
            TRACKMOUSEEVENT t { sizeof(t), TME_LEAVE, w, 0 };
            tracking = TrackMouseEvent(&t);
        }
        send_mouse(T::MouseMove, p, MouseButton::None, wp);
        return 0;
    case WM_MOUSELEAVE:
        tracking = false;
        send_mouse(T::MouseLeave, { -1, -1 }, MouseButton::None, 0);
        return 0;
    case WM_LBUTTONDOWN: press(MouseButton::Primary); return 0;
    case WM_RBUTTONDOWN: press(MouseButton::Secondary); return 0;
    case WM_MBUTTONDOWN: press(MouseButton::Middle); return 0;
    case WM_XBUTTONDOWN: press(extra()); return TRUE;
    case WM_LBUTTONUP: release(MouseButton::Primary); return 0;
    case WM_RBUTTONUP: release(MouseButton::Secondary); return 0;
    case WM_MBUTTONUP: release(MouseButton::Middle); return 0;
    case WM_XBUTTONUP: release(extra()); return TRUE;
    case WM_MOUSEWHEEL:
    case WM_MOUSEHWHEEL: {
        ScreenToClient(w, &p);
        double d = GET_WHEEL_DELTA_WPARAM(wp);
        bool sideways = msg == WM_MOUSEHWHEEL || (wp & MK_SHIFT);
        if (msg == WM_MOUSEWHEEL)
            d = -d;
        send_mouse(T::MouseWheel, p, MouseButton::None, LOWORD(wp), 0, sideways ? d : 0, sideways ? 0 : d);
        return 0;
    }
    case WM_KEYDOWN:
    case WM_KEYUP:
        send_key(w, msg, wp, lp);
        return 0;
    case WM_SYSKEYDOWN:
    case WM_SYSKEYUP:
        send_key(w, msg, wp, lp);
        return wp == VK_F4 ? DefWindowProcW(w, msg, wp, lp) : 0;
    case WM_SETFOCUS:
    case WM_KILLFOCUS:
        on_main([on = msg == WM_SETFOCUS] { s_engine->focus(on); });
        return 0;
    case WM_SETCURSOR:
        if (LOWORD(lp) == HTCLIENT) {
            SetCursor(s_cursor);
            return TRUE;
        }
        break;
    case WM_MOUSEACTIVATE:
        return MA_ACTIVATE;
    case WM_ERASEBKGND:
        return 1;
    case WM_PAINT:
    {
        PAINTSTRUCT s;
        auto dc = BeginPaint(w, &s);
        s_screen.paint(dc, s.rcPaint);
        EndPaint(w, &s);
        return 0;
    }
    case WM_DESTROY:
        // Okno Majestic zniknęło, więc silnik nie ma już dla kogo działać.
        on_main([] { Core::EventLoop::current().quit(0); });
        PostQuitMessage(0);
        return 0;
    }
    return DefWindowProcW(w, msg, wp, lp);
}

static ErrorOr<RefPtr<Engine>> connect(Vector<ByteString> args)
{
    Hub::UIInfo info {};
    info.interface_color_scheme = Web::CSS::PreferredColorScheme::Dark;
    info.supports_private_browsing_windows = true;
    info.reports_scroll_momentum = true;
    info.preferred_languages = { "pl-PL"_string, "pl"_string, "en-US"_string, "en"_string };
    IPC::MessageBuffer buffer;
    IPC::Encoder encoder { buffer };
    TRY(encoder.encode(info));
    args.append(ByteString::formatted("--ui-info={}", encode_hex(buffer.data().span())));
    args.append(ByteString::formatted("--ui-pid={}", Core::System::getpid()));

    auto exe = TRY(Core::System::current_executable_path());
    Core::ProcessSpawnOptions options {
        .name = "ladybird-hub"sv,
        .executable = LexicalPath::join(LexicalPath::dirname(exe), "ladybird-hub.exe"sv).string(),
        .arguments = args,
    };
    auto channel = TRY(Core::System::duplex_pipe());
    auto broker = TRY(Core::System::duplex_pipe());
    options.inherited_handles.append({ "ipc"sv, channel[1] });
    options.inherited_handles.append({ "ui-handle-broker"sv, broker[0] });
    options.new_process_group = true;
    options.without_console = true;
    static auto process = TRY(Core::Process::spawn(options));
    channel[1].close();
    broker[0].close();
    IPC::HandleBroker::install(TRY(IPC::HandleBrokerClient::create(move(broker[1]))));
    auto transport = TRY(IPC::Transport::adopt_pipe(move(channel[0])));
    return adopt_ref(*new Engine(move(transport)));
}

// Argumenty: uchwyt okna Majestic, potem opcje dla Huba.
ErrorOr<int> ladybird_main(Main::Arguments arguments)
{
    if (arguments.strings.size() < 2)
        return Error::from_string_literal("Ten program uruchamia Majestic.");
    auto parent = reinterpret_cast<HWND>(static_cast<uintptr_t>(arguments.strings[1].to_number<u64>().value_or(0)));
    if (!IsWindow(parent))
        return Error::from_string_literal("Brak okna Majestic.");
    SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    setvbuf(stdout, nullptr, _IOFBF, 1 << 16);

    Core::EventLoop loop;
    s_main = Core::EventLoop::current_weak();
    s_cursor = LoadCursorW(nullptr, MAKEINTRESOURCEW(32512));

    std::atomic<bool> ready = false;
    std::thread([&ready, parent] {
        WNDCLASSW c = {};
        c.lpfnWndProc = window_proc;
        c.hInstance = GetModuleHandleW(nullptr);
        c.lpszClassName = L"MajesticWeb";
        RegisterClassW(&c);
        s_window = CreateWindowExW(WS_EX_NOPARENTNOTIFY, c.lpszClassName, L"", WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS, 0, 0, 1, 1, parent, nullptr, c.hInstance, nullptr);
        ready = true;
        ready.notify_one();
        if (!s_window)
            return;
        MSG m;
        while (GetMessageW(&m, nullptr, 0, 0) > 0) {
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }).detach();
    ready.wait(false);
    if (!s_window)
        return Error::from_string_literal("Nie udało się utworzyć okna strony.");

    Vector<ByteString> args;
    for (size_t i = 2; i < arguments.strings.size(); ++i)
        args.append(arguments.strings[i]);
    s_engine = TRY(connect(move(args)));
    if (s_engine->try_initialize().is_error())
        return Error::from_string_literal("Hub nie przyjął połączenia");

    auto root = LexicalPath::dirname(TRY(Core::System::current_executable_path()));
    auto theme = [&](StringView name) -> ErrorOr<Core::AnonymousBuffer> {
        for (auto const* d : { "../share/Lagom/themes", "share/Lagom/themes", "themes" })
            if (auto r = Gfx::load_system_theme(ByteString::formatted("{}/{}/{}", root, d, name)); !r.is_error())
                return r;
        return Error::from_string_literal("Brak plików motywu Ladybirda.");
    };
    s_engine->light = TRY(theme("Default.ini"sv));
    s_engine->dark_theme = TRY(theme("Dark.ini"sv));
    s_engine->async_ui_did_start();
    s_engine->async_page_host_create(page_host);

    std::thread([] {
        std::string line;
        char part[65536];
        while (fgets(part, sizeof(part), stdin)) {
            line += part;
            if (line.back() != '\n')
                continue;
            on_main([s = ByteString { line.data(), line.size() }] {
                auto j = JsonValue::from_string(s);
                if (!j.is_error() && j.value().is_object())
                    s_engine->command(j.value().as_object());
            });
            line.clear();
        }
        on_main([] { Core::EventLoop::current().quit(0); });
    }).detach();

    JsonObject o;
    o.set("e"sv, "ready"sv);
    emit(o);
    auto code = loop.exec();
    Core::Process::terminate_immediately(code);
}
