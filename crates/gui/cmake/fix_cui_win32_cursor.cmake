# Local compatibility patch for CUI f9597a30d3bba4f7ef3e0f918e31c28bdcd4d2a3.
# An obscured window must never set the process-wide mouse cursor just
# because the pointer falls inside its geometric client rectangle.
# Fail closed if the pinned source changes; applying twice is harmless.
function(orca_fix_cui_win32_cursor source_file)
  file(READ "${source_file}" source)
  string(REPLACE "\r\n" "\n" source "${source}")
  set(before [=[    POINT p;
    GetCursorPos(&p);
    ScreenToClient(w->hwnd, &p);
    if (p.x >= 0 && p.y >= 0 && p.x < w->width && p.y < w->height) SetCursor(w->cursors[c]);]=])
  set(after [=[    POINT p;
    RECT client;
    /* SetCursor affects the thread's actual pointer, not just this HWND.
       Respect z-order and the native non-client resize/title-bar cursor. */
    if (GetCursorPos(&p) && WindowFromPoint(p) == w->hwnd &&
        ScreenToClient(w->hwnd, &p) && GetClientRect(w->hwnd, &client) &&
        PtInRect(&client, p)) {
        SetCursor(w->cursors[c]);
    }]=])
  string(FIND "${source}" "${before}" old_pos)
  string(FIND "${source}" "${after}" new_pos)
  if(old_pos EQUAL -1 AND NOT new_pos EQUAL -1)
    return()
  endif()
  if(old_pos EQUAL -1 OR NOT new_pos EQUAL -1)
    message(FATAL_ERROR "Unexpected CUI Win32 cursor implementation; review dotOrcA cursor patch")
  endif()
  string(LENGTH "${before}" before_len)
  math(EXPR end_pos "${old_pos} + ${before_len}")
  string(SUBSTRING "${source}" ${end_pos} -1 tail)
  string(FIND "${tail}" "${before}" duplicate)
  if(NOT duplicate EQUAL -1)
    message(FATAL_ERROR "Ambiguous CUI Win32 cursor patch")
  endif()
  string(REPLACE "${before}" "${after}" patched "${source}")
  file(WRITE "${source_file}" "${patched}")
  message(STATUS "Applied dotOrcA CUI Win32 cursor ownership fix")
endfunction()
