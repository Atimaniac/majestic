// Wygenerowane przez stub.pl
#pragma once
#define HUB_CLIENT_STUBS \
    virtual void crash_reports_changed() override { } \
    virtual void request_finished(u64, bool, Optional<u32>, Vector<HTTP::Header>, ByteString) override { } \
    virtual void app_open_new_tab(Vector<URL::URL>) override { } \
    virtual void app_open_new_window(Vector<URL::URL>, WebView::IsPrivate) override { } \
    virtual void view_selected_text(u64, u64, Optional<ByteString>) override { } \
    virtual void view_close_preflight_finished(u64, u64, bool) override { } \
    virtual void view_page_dumps(u64, u64, Optional<String>) override { } \
    virtual void platform_features_description(u64, ByteString) override { } \
    virtual void pip_open(u64, u64, Gfx::IntSize) override { } \
    virtual void pip_hide(u64) override { } \
    virtual void pip_set_video_size(u64, Gfx::IntSize) override { } \
    virtual void pip_close(u64) override { } \
    virtual void extension_shortcuts_changed(Vector<String>, Vector<String>) override { } \
    virtual void extension_actions_changed(Vector<Hub::ExtensionAction>, bool) override { } \
    virtual void extension_sidebar_open(u64, u64, String) override { } \
    virtual void extension_sidebar_visibility(u64, bool) override { } \
    virtual void extension_sidebar_close(u64) override { } \
    virtual void extension_popup_open(u64, u64, String, Gfx::IntSize) override { } \
    virtual void extension_popup_resize(u64, Gfx::IntSize) override { } \
    virtual void extension_popup_show(u64) override { } \
    virtual void extension_popup_close(u64) override { } \
    virtual void extension_install_prompt(Hub::ExtensionInstallPrompt) override { } \
    virtual void extension_permission_prompt(Hub::ExtensionPermissionPrompt) override { } \
    virtual void extension_permission_prompt_close(u64) override { } \
    virtual void extension_notice(String, String) override { } \
    virtual void choose_extension_to_install() override { } \
    virtual void notification_show(u64, u64, Optional<u64>, Web::NotificationsAPI::NotificationData, String, Optional<Gfx::ShareableBitmap>) override { } \
    virtual void notification_close(u64) override { } \
    virtual void media_session_update(Optional<Web::MediaSession::MediaSessionState>) override { } \
    virtual void geolocation_start() override { } \
    virtual void geolocation_request_position(u64) override { } \
    virtual void geolocation_cancel_position_request(u64) override { } \
    virtual void geolocation_start_watching(u64) override { } \
    virtual void geolocation_stop_watching(u64) override { } \
    virtual void translator_detect_language(u64, Web::TranslationLanguageSample) override { } \
    virtual void translator_target_languages(u64, String, Vector<String>) override { } \
    virtual void translator_create_session(u64, String, String, bool) override { } \
    virtual void translator_choose_session_model_again(u64, bool) override { } \
    virtual void translator_close_session(u64) override { } \
    virtual void translator_translate(u64, u64, Web::TranslationUnit) override { } \
    virtual void translator_open_language_download_settings() override { } \
    virtual void capture_request_authorization(WebView::CaptureDevice) override { } \
    virtual void default_browser_make_default() override { } \
    virtual void gamepad_start(bool) override { } \
    virtual void gamepad_set_polling(bool) override { } \
    virtual void gamepad_rumble(u32, u16, u16, u32) override { } \
    virtual void gamepad_rumble_triggers(u32, u16, u16, u32) override { } \
    virtual void spell_checker_close_document(i64) override { } \
    virtual void spell_checker_check(u64, i64, Utf16String) override { } \
    virtual void spell_checker_guesses(u64, i64, Utf16String) override { } \
    virtual void spell_checker_ignore(i64, Utf16String) override { } \
    virtual void spell_checker_learn(i64, Utf16String) override { } \
    virtual void spell_checker_suggest(u64, i64, Utf16String, u32) override { } \
    virtual void spell_checker_find_text_replacement(u64, i64, Utf16String) override { } \
    virtual void app_focus_view_from_notification(u64) override { } \
    virtual void app_open_url_in_new_tab_from_notification(URL::URL, Optional<u64>, WebView::IsPrivate) override { } \
    virtual void external_url_resolve_handler(u64, URL::URL) override { } \
    virtual void external_url_launch(u64, u64, URL::URL) override { } \
    virtual void external_url_release_handler(u64) override { } \
    virtual void download_added(Hub::DownloadState) override { } \
    virtual void download_updated(Hub::DownloadState) override { } \
    virtual void download_removed(u64, WebView::IsPrivate) override { } \
    virtual void app_open_url_in_new_tab(URL::URL, Web::HTML::ActivateTab, Optional<u64>, WebView::IsPrivate) override { } \
    virtual void app_open_url_in_new_window(URL::URL, WebView::IsPrivate) override { } \
    virtual void app_open_navigation_in_new_tab(Web::HTML::PreparedNavigationDescriptor, Web::HTML::ActivateTab, Optional<u64>, WebView::IsPrivate) override { } \
    virtual void app_open_navigation_in_new_window(Web::HTML::PreparedNavigationDescriptor, WebView::IsPrivate) override { } \
    virtual void app_set_clipboard_text(String, WebView::Application::ClipboardType) override { } \
    virtual void app_insert_clipboard_item(Web::Clipboard::SystemClipboardItem) override { } \
    virtual void app_update_tabs_display() override { } \
    virtual void app_did_clear_history_since(UnixDateTime) override { } \
    virtual void app_quit_for_signal() override { } \
    virtual void app_did_enable_devtools(u16) override { } \
    virtual void app_did_disable_devtools() override { } \
    virtual void app_gpu_painting_changed(bool) override { } \
    virtual void app_open_urls_in_new_tabs(Vector<URL::URL>) override { } \
    virtual void app_open_view_in_new_tab(u64, Optional<u64>, WebView::IsPrivate, Web::HTML::ActivateTab) override { } \
    virtual void window_request(WebView::WindowRequest) override { } \
    virtual void extension_history_search(WebView::ExtensionHistorySearch) override { } \
    virtual void extension_bookmarks_read(u64) override { } \
    virtual void extension_sessions_request(u64, bool, Optional<u64>) override { } \
    virtual void app_display_error_dialog(String) override { } \
    virtual void app_display_openssl_mismatch(String, String) override { } \
    virtual void app_display_update_check_result(WebView::UpdateCheckResult::Kind, Optional<String>, Optional<URL::URL>, WebView::InstallMethod, WebView::UpdateCheckTrigger) override { } \
    virtual void app_display_download_confirmation_dialog(String, ByteString) override { } \
    virtual void app_read_clipboard_text(u64, WebView::Application::ClipboardType) override { } \
    virtual void app_read_clipboard_item(u64) override { } \
    virtual void app_ask_user_for_download_path(u64, ByteString) override { } \
    virtual void settings_changed(ByteString, u64) override { } \
    virtual void private_host_settings_forgotten() override { } \
    virtual void web_ui_opened(u64, String, WebView::IsPrivate) override { } \
    virtual void web_ui_message(u64, String, JsonValue) override { } \
    virtual void web_ui_closed(u64) override { } \
    virtual void view_request_context_menu(u64, WebView::ContextMenuRequest) override { } \
    virtual void view_session_history_changed(u64, WebView::SessionHistorySnapshot, URL::URL) override { } \
    virtual void view_visited_page(u64, URL::URL, Optional<String>, WebView::HistoryVisitTransition) override { } \
    virtual void view_visited_page_title_change(u64, URL::URL, String) override { } \
    virtual void view_did_make_link_to_highlight(u64, Optional<URL::URL>) override { } \
    virtual void view_favicon_change(u64, Optional<Gfx::ShareableBitmap>, Optional<URL::URL>, Vector<URL::URL>) override { } \
    virtual void view_request_before_unload(u64, u64, String) override { } \
    virtual void view_request_external_url_confirmation(u64, u64, URL::URL, URL::Origin, String) override { } \
    virtual void view_request_permission(u64, u64, WebView::PermissionPromptRequest) override { } \
    virtual void view_request_passkey_choice(u64, u64, WebView::PasskeyChoiceKind, String, Vector<Utf16String>) override { } \
    virtual void view_request_security_key_prompt(u64, u64, WebView::SecurityKeyPromptKind, String, ByteBuffer) override { } \
    virtual void view_update_phone_prompt(u64, WebView::PhonePromptState) override { } \
    virtual void view_dismiss_passkey_prompt(u64) override { } \
    virtual void view_request_pin(u64, u64, WebView::PinPromptReason, String) override { } \
    virtual void view_show_passkey_message(u64, WebView::PasskeyMessage, String) override { } \
    virtual void view_request_date_picker(u64, u64, Utf16String, Utf16String, Utf16String, Utf16String) override { } \
    virtual void view_request_dictionary_lookup(u64, WebView::DictionaryLookup, Gfx::IntPoint) override { } \
    virtual void view_open_new_view(u64, u64, Hub::ViewState, Web::HTML::ActivateTab, Web::HTML::WebViewHints) override { } \
    virtual void view_update_zoom(u64) override { } \
    virtual void view_navigation_load_start(u64, URL::URL) override { } \
    virtual void view_navigation_load_finish(u64, URL::URL) override { } \
    virtual void view_install_backing_stores(u64, u64, Vector<i32>, Vector<Gfx::SharedImage>) override { } \
    virtual void view_add_backing_stores(u64, Vector<i32>, Vector<Gfx::SharedImage>) override { } \
    virtual void view_retire_backing_stores(u64, Vector<i32>) override { } \
    virtual void view_present_backing_store(u64, u64, i32, Gfx::IntSize, double) override { } \
    virtual void view_accept_presented_backing_store(u64, i32, Gfx::IntRect) override { } \
    virtual void view_keep_front_backing_store_as_backup(u64) override { } \
    virtual void view_clear_backup_backing_store(u64) override { } \
    virtual void view_clear_backing_stores(u64) override { } \
    virtual void page_host_set_remote_layer(u64, Compositing::RemoteLayerHostHandle) override { } \
    virtual void page_host_did_hold_synchronized_resize_frame(u64, u64) override { } \
    virtual void page_host_did_commit_synchronized_resize(u64, u64) override { } \
    virtual void view_did_present_frame_in_remote_layer(u64, Gfx::IntSize, double) override { } \
    virtual void view_did_take_frame_snapshot(u64, u64, Optional<Gfx::ShareableBitmap>) override { } \
    virtual void view_finish_handling_key_event(u64, u64, Web::KeyEvent) override { } \
    virtual void view_finish_handling_mouse_event(u64, u64, Web::MouseEvent, Web::EventResult) override { } \
    virtual void view_finish_handling_drag_event(u64, u64, Web::DragEvent) override { } \
    virtual void view_release_input(u64, u64) override { } \
    virtual void view_state_changed(u64, Hub::ViewState) override { } \
    virtual void view_single_word_host_resolved(u64, u64, URL::URL) override { } \
    virtual void view_load_start(u64) override { } \
    virtual void view_load_finish(u64, URL::URL) override { } \
    virtual void view_activate_tab(u64) override { } \
    virtual void view_activate_tab_and_window(u64) override { } \
    virtual void view_close(u64) override { } \
    virtual void view_discard(u64) override { } \
    virtual void view_link_hover(u64, URL::URL) override { } \
    virtual void view_link_unhover(u64) override { } \
    virtual void view_title_change(u64, Utf16String) override { } \
    virtual void view_url_change(u64, URL::URL) override { } \
    virtual void view_loading_state_change(u64, bool) override { } \
    virtual void view_top_level_navigation_commit(u64, bool) override { } \
    virtual void view_browser_history_traversal_complete(u64) override { } \
    virtual void view_cursor_change(u64, Gfx::Cursor) override { } \
    virtual void view_input_method_state_change(u64) override { } \
    virtual void view_enter_tooltip_area(u64, ByteString) override { } \
    virtual void view_leave_tooltip_area(u64) override { } \
    virtual void view_content_blocking_change(u64, WebView::ContentBlockingSnapshot) override { } \
    virtual void view_request_alert(u64, Utf16String) override { } \
    virtual void view_request_confirm(u64, Utf16String) override { } \
    virtual void view_request_prompt(u64, Utf16String, Utf16String) override { } \
    virtual void view_request_set_prompt_text(u64, Utf16String) override { } \
    virtual void view_request_authentication(u64, u64, URL::URL, bool) override { } \
    virtual void view_cancel_authentication_request(u64, u64) override { } \
    virtual void view_page_cover_change(u64, bool) override { } \
    virtual void view_before_browser_initiated_navigation(u64) override { } \
    virtual void view_request_accept_dialog(u64) override { } \
    virtual void view_request_dismiss_dialog(u64) override { } \
    virtual void view_request_website_issue_report(u64) override { } \
    virtual void view_request_screenshot(u64) override { } \
    virtual void view_accessibility_tree_received(u64, u64, WebView::EncodedAccessibilityTree) override { } \
    virtual void view_accessibility_tree_changed(u64, u64, u64, WebView::EncodedAccessibilityTreeDelta) override { } \
    virtual void view_accessibility_focus_changed(u64, i64) override { } \
    virtual void view_restore_window(u64) override { } \
    virtual void view_reposition_window(u64, Gfx::IntPoint) override { } \
    virtual void view_resize_window(u64, Gfx::IntSize) override { } \
    virtual void view_maximize_window(u64) override { } \
    virtual void view_minimize_window(u64) override { } \
    virtual void view_fullscreen_window(u64) override { } \
    virtual void view_exit_fullscreen_window(u64) override { } \
    virtual void view_pointer_lock_change(u64, bool, String) override { } \
    virtual void view_request_color_picker(u64, u64, Color) override { } \
    virtual void view_withdraw_color_picker(u64) override { } \
    virtual void view_withdraw_date_picker(u64) override { } \
    virtual void view_withdraw_file_picker(u64) override { } \
    virtual void view_cancel_permission_prompt(u64, WebView::PermissionPromptRequest) override { } \
    virtual void view_request_paste_confirmation(u64, u64) override { } \
    virtual void view_cancel_paste_confirmation(u64) override { } \
    virtual void view_tab_indicator_change(u64, WebView::TabIndicator, bool) override { } \
    virtual void view_request_file_picker(u64, u64, Web::HTML::FileFilter, Web::HTML::AllowMultipleFiles) override { } \
    virtual void view_show_validation_message(u64, Gfx::IntPoint, Utf16String) override { } \
    virtual void view_close_select_dropdown(u64) override { } \
    virtual void view_request_select_dropdown(u64, u64, Gfx::IntRect, float, Vector<Web::HTML::SelectItem>) override { } \
    virtual void view_picture_in_picture_control_activated(u64, Compositing::PictureInPictureControl) override { } \
    virtual void view_find_in_page(u64, size_t, Optional<size_t>) override { } \
    virtual void view_page_background_color_change(u64, Gfx::Color) override { } \
    virtual void view_screen_wake_lock_state_changed(u64, Web::ScreenWakeLockState) override { } \
    virtual void view_web_content_crashed(u64, WebView::ViewImplementation::WebContentCrashReason) override { } \
    virtual void view_crash_overlay_state_change(u64, bool) override { } \
    virtual void view_crash_report_saved(u64) override { } \
    virtual void view_performance_stats(u64, WebView::TabPerformanceStats) override { } \
    virtual void view_compositor_layers_change(u64, Compositing::CompositorLayersDescription) override { } \

