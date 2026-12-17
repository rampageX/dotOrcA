# Backport the loop-style live frame registration from newer CUI to the
# pinned f9597a30 revision. The GUI also guards synchronous native message
# reentrancy while one of its four content builders is active.
function(orca_resize_replace file before after)
  file(READ "${file}" source)
  string(REPLACE "\r\n" "\n" source "${source}")
  string(FIND "${source}" "${after}" done)
  if(NOT done EQUAL -1)
    return()
  endif()
  string(FIND "${source}" "${before}" pos)
  if(pos EQUAL -1)
    message(FATAL_ERROR "Unexpected pinned CUI resize source: ${file}")
  endif()
  string(LENGTH "${before}" n)
  math(EXPR end "${pos} + ${n}")
  string(SUBSTRING "${source}" ${end} -1 tail)
  string(FIND "${tail}" "${before}" duplicate)
  if(NOT duplicate EQUAL -1)
    message(FATAL_ERROR "Ambiguous pinned CUI resize source: ${file}")
  endif()
  string(REPLACE "${before}" "${after}" source "${source}")
  file(WRITE "${file}" "${source}")
endfunction()

function(orca_fix_cui_live_resize root)
  set(header "${root}/include/cui/cui_app.h")
  set(app "${root}/src/platform/cui_app.c")
  set(win "${root}/src/platform/cui_app_win32.c")
  orca_resize_replace("${header}"
    [=[CUI_API bool cui_app_frame(cui_app *app);]=]
    [=[CUI_API bool cui_app_frame(cui_app *app);
/* Register the same content builder used by the ordinary frame loop.
 * The blocked flag is UI-thread-only: suppress nested live drawing while
 * an app content builder is inside a synchronous native callback. */
CUI_API void cui_app_set_live_frame(cui_app *app, void (*frame)(cui_ctx *, void *), void *user);
CUI_API void cui_app_set_live_frame_blocked(bool blocked);]=])
  orca_resize_replace("${app}"
    [=[static cui_app *cui__current_app;]=]
    [=[static cui_app *cui__current_app;
static bool cui__live_frame_blocked;
void cui_app_set_live_frame_blocked(bool blocked) { cui__live_frame_blocked = blocked; }
void cui_app_set_live_frame(cui_app *app, void (*frame)(cui_ctx *, void *), void *user) {
    if (!app) return;
    app->frame_cb = frame;
    app->frame_user = frame ? user : NULL;
}]=])
  orca_resize_replace("${app}"
    [=[    if (!app->frame_cb || app->in_live_resize) {]=]
    [=[    if (!app->running || app->in_live_resize || cui__live_frame_blocked) return;
    if (!app->frame_cb) {]=])
  orca_resize_replace("${app}"
    [=[    app->frame_cb(app->ui, app->frame_user);
    cui__app_render(app);]=]
    [=[    app->frame_cb(app->ui, app->frame_user);
    /* Native resize/paint may invalidate pixels even if the draw hashes
       match the previous frame; always present this complete live frame. */
    app->force_present = true;
    cui__app_render(app);]=])
  orca_resize_replace("${win}"
    [=[        EndPaint(hwnd, &ps);
        if (w && w->in_size_move) cui__app_live_frame(app);]=]
    [=[        EndPaint(hwnd, &ps);
        app->force_present = true;
        if (w && w->in_size_move) cui__app_live_frame(app);]=])
  message(STATUS "Applied dotOrcA CUI live resize support")
endfunction()
