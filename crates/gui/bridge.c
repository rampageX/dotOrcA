#define WIN32_LEAN_AND_MEAN
#define COBJMACROS
#include <windows.h>
#include <shlobj.h>
#include <shellapi.h>
#include <shobjidl.h>
#include <cui/cui.h>
#include <cui/cui_app.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <wchar.h>
#include "labels.h"

/* Input is borrowed, length-delimited UTF-8. Output is caller-owned and
   NUL terminated. Negative returns indicate an ABI or callback failure. */
typedef struct {
    uint32_t id;
    uint32_t flags;
    int32_t percent;
    uint32_t video_acceleration;
    char name[1024];
    char status[512];
    char video[512];
} orca_job_row;

extern int32_t orca_add_path(const char *path, size_t path_len);
extern int32_t orca_import_clipboard(const char *text, size_t len);
extern int32_t orca_start(const char *size, size_t size_len, int32_t mode, int32_t codec, uint32_t edge, int32_t fps);
extern int32_t orca_action(uint32_t action, uint32_t id);
extern int32_t orca_archive_delete_count(void);
extern int32_t orca_warning_batch_count(void);
extern int32_t orca_frame(char *out, size_t capacity, uint32_t *count);
extern int32_t orca_taskbar_progress(void);
extern int32_t orca_row(uint32_t index, orca_job_row *out, size_t capacity);
extern int32_t orca_open_path(uint32_t id, uint32_t kind, uint16_t *out, size_t capacity);
typedef struct {
    uint32_t total,finished,slots,saved,warnings,skipped,failed,cancelled;
    uint64_t released_bytes,pending_bytes,normal_released_bytes,normal_pending_bytes;
    uint32_t archive_same_name,normal_same_name;
} orca_queue_summary;
extern int32_t orca_summary(orca_queue_summary *out,size_t capacity,char *notice,size_t notice_capacity);
extern int32_t orca_row_matches(uint32_t index,uint32_t filter);
extern int32_t orca_detail(uint32_t id, uint32_t section, char *out, size_t capacity);
extern int32_t orca_ui_init(int32_t system_zh);
extern int32_t orca_set_language(int32_t zh);
typedef struct { int32_t x,y,width,height,state,has_position; } orca_placement;
extern int32_t orca_load_placement(int32_t kind, orca_placement *out);
extern int32_t orca_save_placement(int32_t kind, const orca_placement *value);
typedef struct { char mib[24],percent[24]; int32_t mode,codec,resolution,fps; } orca_settings;
extern int32_t orca_load_settings(orca_settings *out);
extern int32_t orca_save_settings(const orca_settings *value);
extern int32_t orca_get_directory(int32_t kind,char *out,size_t cap);
typedef struct { char retry[12],budget[12],peak[12],vbv[12]; int32_t bpp,recover,web_optimize; } orca_policy;
extern int32_t orca_get_policy(orca_policy *out,int32_t defaults);
typedef struct { int32_t multipass,b_frames,b_reference,lookahead,spatial_aq,temporal_aq,limit_enabled,limit_mbps; } orca_nvenc;
extern int32_t orca_get_nvenc(int32_t codec,orca_nvenc *out,int32_t defaults);
extern int32_t orca_set_nvenc(const orca_nvenc *profiles,size_t count);
extern int32_t orca_get_archive(int32_t *mode,int32_t *same_name);
extern int32_t orca_get_retain_review(void);
extern int32_t orca_get_parallel_jobs(void);
extern int32_t orca_get_output_mode(void);
extern int32_t orca_get_normal_same_name(void);
extern int32_t orca_set_advanced(const char *output,size_t on,const char *tools,size_t tn,const orca_policy *policy,int32_t archive_mode,const char *archive_path,size_t archive_len,int32_t same_name,int32_t retain_review,int32_t parallel_jobs,int32_t output_mode,int32_t normal_same_name);
#define DIR_CAP 131072
#define ORCA_ADVANCED 0x1ff0
#define ORCA_CLIPBOARD 0x1fe0
#define ORCA_NVENC 0x1fd0
#define ORCA_TASKBAR_TIMER 0x4f52
#define DETAIL_CAP 131072
typedef struct {
    cui_app *app;
    uint32_t id;
    int language;
    int font_ok;
    char sections[5][DETAIL_CAP];
    char scratch[DETAIL_CAP];
    char all[DETAIL_CAP * 2];
} detail_state;

enum { CANCEL = 1, CLEAR_FINISHED, CLEAR_ALL, RESET, ARCHIVE_DELETE, REVIEW_REPLACE, REVIEW_BATCH };
static const uint32_t edges[] = { 3840, 2560, 1920, 1280 };

typedef struct {
    char mib[24];
    char percent[24];
    int target_mode;
    int codec;
    int resolution;
    int fps;
    cui_app *main_app;
    detail_state *detail;
    int language;
    int font_pending;
    int font_tried;
    int font_ok;
    int callback_error;
    int icon_tried;
    bool confirm_clear_all;
    bool confirm_archive_delete;
    bool confirm_review_replace;
    bool confirm_review_batch;
    int review_batch_count;
    uint32_t review_id;
    char review_name[1024];
    bool clipboard_pending;
    bool context_pending;
    uint32_t context_id;
    POINT context_pos;
    bool advanced_pending;
    cui_app *advanced_app;
    int advanced_language;
    int advanced_font_ok;
    int advanced_error;
    bool nvenc_pending;
    cui_app *nvenc_app;
    int nvenc_language,nvenc_font_ok,nvenc_error;
    orca_nvenc nvenc[3];
    char nvenc_limit[3][12];
    orca_policy policy;
    char output_dir[DIR_CAP],tools_dir[DIR_CAP],archive_dir[DIR_CAP];
    int32_t archive_mode,archive_same_name,retain_review,parallel_index,output_mode,normal_same_name;
    WNDPROC old_proc;
    ITaskbarList3 *taskbar;
    UINT taskbar_created_msg;
    bool taskbar_com_owned;
    bool taskbar_com_ready;
    bool taskbar_dirty;
    bool taskbar_recreate;
    int32_t taskbar_last;
    ULONGLONG taskbar_retry_at;
    ULONGLONG taskbar_refresh_at;
    bool taskbar_timer;
    bool taskbar_refreshing;
    HRESULT taskbar_error;
    uint32_t last_row_click;
    ULONGLONG last_row_click_time;
    POINT last_row_click_pos;
    bool row_click_seen;
    uint32_t result_filter; /* 0 all; 1 saved; 2 warning; 3 skipped; 4 failed; 5 cancelled */
} window_state;

#include "shell_input.h"

/* No font bundled: read a local Windows font by a wide filesystem path.
   File bytes are copied by CUI; the transient buffer is then freed. */
static int load_system_cjk(cui_ctx *ui) {
    static const wchar_t *names[] = { L"\\Fonts\\simhei.ttf", L"\\Fonts\\msyh.ttc", L"\\Fonts\\simsun.ttc" };
    wchar_t dir[MAX_PATH], path[MAX_PATH];
    UINT n = GetWindowsDirectoryW(dir, MAX_PATH);
    if (!n || n >= MAX_PATH) return 0;
    for (size_t i = 0; i < sizeof(names)/sizeof(names[0]); ++i) {
        if (n + wcslen(names[i]) >= MAX_PATH) continue;
        wcscpy(path, dir); wcscat(path, names[i]);
        FILE *f = _wfopen(path, L"rb");
        if (!f) continue;
        if (fseek(f, 0, SEEK_END) != 0) { fclose(f); continue; }
        long len = ftell(f);
        if (len <= 0 || len > 64L*1024*1024 || fseek(f, 0, SEEK_SET) != 0) { fclose(f); continue; }
        unsigned char *buf = (unsigned char *)malloc((size_t)len);
        if (!buf) { fclose(f); continue; }
        size_t read = fread(buf, 1, (size_t)len, f);
        fclose(f);
        cui_font font = read == (size_t)len ? cui_font_load_memory(ui, buf, read, true) : -1;
        free(buf);
        if (font >= 0) {
            cui_font_add_fallback(ui, CUI_FONT_BODY, font);
            cui_font_add_fallback(ui, CUI_FONT_MEDIUM, font);
            cui_font_add_fallback(ui, CUI_FONT_DISPLAY, font);
            cui_font_add_fallback(ui, CUI_FONT_MONO, font);
            return 1;
        }
    }
    return 0;
}


static void collect_drop(cui_ctx *ui, window_state *window) {
    int count = cui_dropped_file_count(ui);
    if (count <= 0) return;
    window->callback_error = 0;
    for (int i = 0; i < count; ++i) {
        const char *path = cui_dropped_file(ui, i);
        if (!path || orca_add_path(path, strlen(path)) < 0) {
            window->callback_error = 1;
        }
    }
}

static void action(cui_ctx *ui, window_state *window, uint32_t command, uint32_t id) {
    window->callback_error = orca_action(command, id) < 0;
    cui_request_redraw(ui);
}


static int apply_window_icon(HWND hwnd);
static void frame(cui_ctx *ui,void *user);
static void detail_frame(cui_ctx *ui,void *user);
static void advanced_frame(cui_ctx *ui,void *user);
static void nvenc_frame(cui_ctx *ui,void *user);
static void close_detail(window_state *window) {
    detail_state *d = window->detail;
    if (!d) return;
    cui_window_placement p;
    if (cui_app_placement(d->app, &p)) {
        orca_placement saved = {p.x,p.y,p.width,p.height,p.state == CUI_WINDOW_MAXIMIZED,p.has_position};
        orca_save_placement(1,&saved);
    }
    cui_app_set_live_frame(d->app,NULL,NULL);
    cui_app_destroy(d->app);
    free(d);
    window->detail = NULL;
}
static int open_detail(window_state *window, uint32_t id) {
    if (window->detail) {
        if (window->detail->id != id) {
            window->detail->id = id;
            memset(window->detail->sections, 0, sizeof(window->detail->sections));
        }
        HWND existing=(HWND)cui_app_native_window(window->detail->app);
        if (IsIconic(existing)) ShowWindow(existing,SW_RESTORE);
        SetForegroundWindow((HWND)cui_app_native_window(window->detail->app));
        return 1;
    }
    detail_state *d = (detail_state *)calloc(1,sizeof(*d));
    if (!d) return 0;
    orca_placement saved;
    cui_window_placement placement = {0};
    if (orca_load_placement(1,&saved) == 1) {
        placement.x=saved.x; placement.y=saved.y;
        placement.width=saved.width; placement.height=saved.height;
        placement.state=saved.state ? CUI_WINDOW_MAXIMIZED : CUI_WINDOW_NORMAL;
        placement.has_position=saved.has_position != 0;
    }
    cui_app_desc desc = {.title=orca_label(L_DETAILS), .width=740, .height=760,
        .min_width=480, .min_height=340, .theme=CUI_THEME_DARK,
        .renderer=CUI_RENDERER_SOFTWARE, .continuous=false,
        .placement=placement.width ? &placement : NULL};
    d->app = cui_app_create(&desc);
    if (!d->app) { free(d); return 0; }
    d->id=id; d->language=window->language;
    HWND hwnd=(HWND)cui_app_native_window(d->app);
    DragAcceptFiles(hwnd,FALSE);
    apply_window_icon(hwnd);
    d->font_ok=load_system_cjk(cui_app_ui(d->app));
    window->detail=d;
    cui_app_set_live_frame(d->app,detail_frame,window);
    return 1;
}
/* Both app contexts are pumped on the GUI thread. No nested modal loop.
   Main snapshots are refreshed first; the detail view only reads by job ID. */
static float detail_height(cui_ctx *ui,const char *text,float max_height) {
    float width=cui_viewport_size(ui).x-88.0f;
    if(width<120.0f)width=120.0f;
    cui_theme *theme=cui_theme_get(ui);
    float size=theme->text_body*theme->font_scale;
    float lines=0;
    const char *p=text;
    while(*p && lines*size*1.5f<max_height) {
        const char *e=strchr(p,'\n');
        int len=e?(int)(e-p):(int)strlen(p);
        float w=cui_measure_text(ui,CUI_FONT_BODY,size,p,len).width;
        int n=(int)(w/width)+1;
        lines+=(float)n+(n>1?1.0f:0.0f);
        if(!e)break;
        p=e+1;
    }
    float h=lines*size*1.5f+18.0f;
    return h<36.0f?36.0f:(h>max_height?max_height:h);
}
static int prefix(const char *s,const char *p){return strncmp(s,p,strlen(p))==0;}
static cui_color line_color(cui_ctx *ui,uint32_t section,const char *s) {
    if(prefix(s,"Source:")||prefix(s,"Source file:")||prefix(s,"Source path:")||prefix(s,"源文件：")||
       prefix(s,"Destination:")||prefix(s,"目标文件：")||prefix(s,"Saved output:")||prefix(s,"已保存："))
        return cui_color_of(ui,CUI_COLOR_TEXT_SECONDARY);
    if(section==4)return cui_color_of(ui,CUI_COLOR_DANGER);
    if(prefix(s,"Video:")||prefix(s,"视频：")||prefix(s,"Planned output:")||prefix(s,"计划输出："))
        return CUI_RGBA(0x91d5ffff);
    if(prefix(s,"Color:")||prefix(s,"色彩："))return CUI_RGBA(0xe0b0ffff);
    if(prefix(s,"Audio:")||prefix(s,"音频：")||prefix(s,"Subtitle:")||prefix(s,"字幕："))
        return CUI_RGBA(0x8ce0ceff);
    if(section==2||section==3)return CUI_RGBA(0x9de8acff);
    if(section==1)return CUI_RGBA(0xffd38aff);
    return CUI_RGBA(0xb9d9ffff);
}
static void detail_field(cui_ctx *ui,uint32_t section,char *line,size_t cap,float max_height) {
    cui_theme *theme=cui_theme_get(ui);
    cui_color prev=theme->colors[CUI_TOKEN_FOREGROUND];
    theme->colors[CUI_TOKEN_FOREGROUND]=line_color(ui,section,line);
    cui_textarea(ui,"readonly",line,cap,.read_only=true,.width=CUI_FILL,.height=detail_height(ui,line,max_height));
    theme->colors[CUI_TOKEN_FOREGROUND]=prev;
}
static void tick_detail(window_state *window) {
    detail_state *d=window->detail;
    if (!d) return;
    if (orca_detail(d->id,0,d->scratch,sizeof(d->scratch)) != 1 || !cui_app_frame(d->app)) {
        close_detail(window);
        return;
    }
    detail_frame(cui_app_ui(d->app),window);
    /* End input before pumping messages for another HWND. */
    cui_end_frame(cui_app_ui(d->app));
}
static void detail_frame(cui_ctx *ui,void *user) {
    window_state *window=user;
    detail_state *d=window->detail;
    if(!d)return;
    cui_app_set_live_frame_blocked(true);
    if (d->language != window->language) {
        d->language=window->language;
        cui_app_set_title(d->app,orca_label(L_DETAILS));
    }
    const uint32_t titles[]={L_SOURCE,L_TARGET,L_OUTPUT,L_PROCESS,L_ERRORS};

    cui_column(ui,.width=CUI_FILL,.height=CUI_FILL,.pad=16,.gap=10,.bg=CUI_COLOR_BACKGROUND) {
        cui_heading(ui,orca_label(L_DETAILS),1);
        if (!d->font_ok) cui_secondary(ui,orca_label(L_FONT_ERROR));
        cui_scroll(ui,.id="detail-scroll",.width=CUI_FILL,.height=CUI_FILL,.gap=8) {
            cui_push_id_int(ui,(int)d->id);
            for (uint32_t i=0;i<5;++i) {
                if (orca_detail(d->id,i,d->scratch,sizeof(d->scratch)) == 1 &&
                    strcmp(d->scratch,d->sections[i]) != 0) {
                    memcpy(d->sections[i],d->scratch,strlen(d->scratch)+1);
                }
                cui_push_id_int(ui,(int)i);
                cui_text(ui,orca_label(titles[i]),.color=i==4?CUI_COLOR_DANGER:CUI_COLOR_ACCENT,.font=CUI_FONT_MEDIUM);
                if(i<3) {
                    cui_column(ui,.width=CUI_FILL,.gap=2,.pad=4,.bg=CUI_COLOR_SURFACE) {
                        char *line=d->sections[i];
                        for(int n=0;*line && n<64;++n) {
                            char *e=n==63?NULL:strchr(line,'\n');
                            if(e)*e=0;
                            cui_push_id_int(ui,n);
                            detail_field(ui,i,line,strlen(line)+1,240.0f);
                            cui_pop_id(ui);
                            if(!e)break;
                            *e='\n';line=e+1;
                        }
                    }
                } else {
                    detail_field(ui,i,d->sections[i],sizeof(d->sections[i]),420.0f);
                }
                cui_pop_id(ui);
            }
            cui_pop_id(ui);
        }
        cui_row(ui,.width=CUI_FILL,.gap=8) {
            if (cui_button(ui,orca_label(L_COPY)) &&
                orca_detail(d->id,5,d->all,sizeof(d->all)) == 1) {
                cui_set_clipboard_text(ui,d->all);
            }
            if (cui_button(ui,orca_label(L_CLOSE))) cui_app_quit(d->app);
        }
    }
    /* Do not block the main loop waiting for detail-window input. */
    cui_request_wakeup(ui,0.001f);
    cui_app_set_live_frame_blocked(false);
}

static bool rect_has(cui_rect r, cui_vec2 p) {
    return r.w > 0 && r.h > 0 && p.x >= r.x && p.y >= r.y && p.x < r.x+r.w && p.y < r.y+r.h;
}
static void row_click(cui_ctx *ui, window_state *w, uint32_t id) {
    POINT p;
    if (!GetCursorPos(&p)) return;
    ULONGLONG now=GetTickCount64();
    w->row_click_seen=true;
    if (w->last_row_click==id && now-w->last_row_click_time<=GetDoubleClickTime() &&
        labs(p.x-w->last_row_click_pos.x)<=GetSystemMetrics(SM_CXDOUBLECLK)/2 &&
        labs(p.y-w->last_row_click_pos.y)<=GetSystemMetrics(SM_CYDOUBLECLK)/2) {
        w->last_row_click=0;
        w->callback_error=!open_detail(w,id);
        cui_request_redraw(ui);
    } else {
        w->last_row_click=id;w->last_row_click_time=now;w->last_row_click_pos=p;
    }
}
static bool archive_space_label(int target_mode,const orca_queue_summary *summary,char *out,size_t cap){
    const bool archive=target_mode==2;
    if(archive?!summary->archive_same_name:!summary->normal_same_name)return false;
    const double gib=1073741824.0;
    snprintf(out,cap,orca_label(L_SPACE_RELEASED),
        (double)(archive?summary->released_bytes:summary->normal_released_bytes)/gib,
        (double)(archive?summary->pending_bytes:summary->normal_pending_bytes)/gib);
    return true;
}
static void result_filter_button(cui_ctx *ui,window_state *w,uint32_t filter,const char *label,cui_color color){
    cui_push_id_int(ui,(int)filter);
    if(cui_button(ui,label,.variant=CUI_BUTTON_GHOST,.size=CUI_SIZE_SM,
            .selected=w->result_filter==filter,.color=color)){
        if(w->result_filter!=filter){
            w->result_filter=filter;
            w->last_row_click=0;
            cui_scroll_to(ui,"queue",0);
            cui_request_redraw(ui);
        }
    }
    cui_pop_id(ui);
}
static bool context_allowed(const window_state *w) {
    return !w->confirm_clear_all && !w->confirm_archive_delete && !w->confirm_review_replace && !w->confirm_review_batch;
}
static void context_request(window_state *w, uint32_t id) {
    if (!context_allowed(w) || !GetCursorPos(&w->context_pos)) return;
    w->context_pending=true;
    w->context_id=id;
}
enum { MENU_OPEN_FILE=1, MENU_OPEN_DIR, MENU_OPEN_OUTPUT, MENU_OPEN_OUTPUT_DIR, MENU_IMPORT };
enum { CONTEXT_SOURCE=1, CONTEXT_OUTPUT=2 };
static BOOL context_append(HMENU menu, UINT command, uint32_t label) {
    wchar_t title[128]={0};
    if (!MultiByteToWideChar(CP_UTF8,MB_ERR_INVALID_CHARS,orca_label(label),-1,title,128)) return FALSE;
    return AppendMenuW(menu,MF_STRING,command,title);
}
static HMENU context_menu(uint32_t id, unsigned files) {
    HMENU menu=CreatePopupMenu();
    if (!menu) return NULL;
    BOOL ok;
    if (!id) ok=context_append(menu,MENU_IMPORT,L_CLIPBOARD_IMPORT);
    else if (files==(CONTEXT_SOURCE|CONTEXT_OUTPUT)) {
        ok=context_append(menu,MENU_OPEN_FILE,L_OPEN_SOURCE) &&
            context_append(menu,MENU_OPEN_OUTPUT,L_OPEN_TARGET) &&
            AppendMenuW(menu,MF_SEPARATOR,0,NULL) &&
            context_append(menu,MENU_OPEN_DIR,L_OPEN_SOURCE_DIR) &&
            context_append(menu,MENU_OPEN_OUTPUT_DIR,L_OPEN_TARGET_DIR);
    } else {
        bool output=(files&CONTEXT_OUTPUT)!=0;
        UINT file=output?MENU_OPEN_OUTPUT:MENU_OPEN_FILE;
        UINT dir=output?MENU_OPEN_OUTPUT_DIR:MENU_OPEN_DIR;
        ok=context_append(menu,file,L_OPEN_FILE) && context_append(menu,dir,L_OPEN_FILE_DIR);
        if (ok && !files) {
            EnableMenuItem(menu,file,MF_BYCOMMAND|MF_GRAYED);
            EnableMenuItem(menu,dir,MF_BYCOMMAND|MF_GRAYED);
        }
    }
    if (!ok) { DestroyMenu(menu); return NULL; }
    return menu;
}
static bool context_existing_path(uint32_t id, UINT command, wchar_t *path) {
    if (orca_open_path(id,command,(uint16_t*)path,32768)!=1) return false;
    DWORD attr=GetFileAttributesW(path);
    bool directory=command==MENU_OPEN_DIR||command==MENU_OPEN_OUTPUT_DIR;
    return attr!=INVALID_FILE_ATTRIBUTES && directory==((attr&FILE_ATTRIBUTE_DIRECTORY)!=0);
}
static unsigned context_files(uint32_t id) {
    if (!id) return 0;
    wchar_t *path=(wchar_t*)calloc(32768,sizeof(wchar_t));
    if (!path) return 0;
    unsigned files=0;
    if (context_existing_path(id,MENU_OPEN_FILE,path)) files|=CONTEXT_SOURCE;
    if (context_existing_path(id,MENU_OPEN_OUTPUT,path)) files|=CONTEXT_OUTPUT;
    free(path);
    return files;
}
static void context_error(HWND hwnd) {
    wchar_t message[256]={0};
    MultiByteToWideChar(CP_UTF8,0,orca_label(L_OPEN_ERROR),-1,message,256);
    MessageBoxW(hwnd,message,L"dotOrcA",MB_OK|MB_ICONWARNING);
}
static UINT context_file_command(UINT command) {
    if (command==MENU_OPEN_DIR) return MENU_OPEN_FILE;
    if (command==MENU_OPEN_OUTPUT_DIR) return MENU_OPEN_OUTPUT;
    return command;
}
/* The absolute item PIDL and cidl=0 tell Explorer to open its parent
   folder and select the item itself, not just open the directory. */
static bool context_select_file(const wchar_t *path) {
    HRESULT init=CoInitializeEx(NULL,COINIT_APARTMENTTHREADED);
    if (FAILED(init) && init!=RPC_E_CHANGED_MODE) return false;
    PIDLIST_ABSOLUTE item=NULL;
    HRESULT hr=SHParseDisplayName(path,NULL,&item,0,NULL);
    if (SUCCEEDED(hr)) {
        hr=item?SHOpenFolderAndSelectItems(item,0,NULL,0):E_FAIL;
    }
    if (item) CoTaskMemFree(item);
    if (SUCCEEDED(init)) CoUninitialize();
    return SUCCEEDED(hr);
}
/* Native menu and shell operations run only after CUI has ended its frame.
   No command interpreter, no constructed command line, no filesystem polling. */
static void tick_context(window_state *w) {
    if (!w->context_pending) return;
    w->context_pending=false;
    if (!context_allowed(w)) return;
    HWND hwnd=(HWND)cui_app_native_window(w->main_app);
    HMENU menu=context_menu(w->context_id,context_files(w->context_id));
    if (!menu) { context_error(hwnd); return; }
    UINT cmd=TrackPopupMenu(menu,TPM_RETURNCMD|TPM_NONOTIFY|TPM_RIGHTBUTTON,
        w->context_pos.x,w->context_pos.y,0,hwnd,NULL);
    DestroyMenu(menu);
    if (cmd==MENU_IMPORT) {
        w->clipboard_pending=true;
        cui_request_redraw(cui_app_ui(w->main_app));
        PostMessageW(hwnd,WM_NULL,0,0);
    } else if (cmd>=MENU_OPEN_FILE && cmd<=MENU_OPEN_OUTPUT_DIR) {
        wchar_t *path=(wchar_t*)calloc(32768,sizeof(wchar_t));
        bool ok=false;
        UINT file_cmd=context_file_command(cmd);
        if (path && context_existing_path(w->context_id,file_cmd,path)) {
            if (file_cmd!=cmd) ok=context_select_file(path);
            else ok=(INT_PTR)ShellExecuteW(hwnd,L"open",path,NULL,NULL,SW_SHOWNORMAL)>32;
        }
        free(path);
        if (!ok) context_error(hwnd);
    }
    cui_request_redraw(cui_app_ui(w->main_app));
}
static void draw_job(cui_ctx *ui, window_state *window, uint32_t index, cui_rect viewport) {
    orca_job_row job;
    if (orca_row(index, &job, sizeof(job)) != 1) {
        window->callback_error = 1;
        return;
    }

    cui_push_id_int(ui, (int)job.id);
    cui_vec2 mouse=cui_mouse_pos(ui);
    cui_rect bounds=cui_get_rect(ui,cui_make_id(ui,"job-card"));
    bool button_hit=false;
    cui_column(ui, .id="job-card", .width = CUI_FILL, .pad = 12, .gap = 6, .bg = CUI_COLOR_SURFACE) {
        cui_row(ui, .width = CUI_FILL, .gap = 8) {
            cui_text(ui, job.name, .width = CUI_FILL, .nowrap = true, .font = CUI_FONT_MEDIUM,
                     .color=(job.flags & 4u)?CUI_COLOR_TEXT_MUTED:CUI_COLOR_FOREGROUND);
            if (cui_button(ui, orca_label(L_DETAILS))) {
                window->callback_error = !open_detail(window,job.id);
                cui_request_redraw(ui);
            }
            button_hit=rect_has(cui_last_rect(ui),mouse);
            if(job.flags&64u){
                if(cui_button(ui,orca_label(L_REVIEW_REPLACE),.disabled=orca_archive_delete_count()<0)){
                    window->review_id=job.id;
                    snprintf(window->review_name,sizeof(window->review_name),"%s",job.name);
                    window->confirm_review_replace=true;
                    cui_request_redraw(ui);
                }
                button_hit=button_hit||rect_has(cui_last_rect(ui),mouse);
            }
            if (job.flags & 2u) {
                if (cui_button(ui, orca_label(L_RESET), .disabled=(job.flags&8u)!=0)) {
                    if (window->detail && window->detail->id == job.id) close_detail(window);
                    action(ui, window, RESET, job.id);
                }
            } else if (cui_button(ui, orca_label(L_CANCEL), .disabled = (job.flags & 1u) == 0)) {
                action(ui, window, CANCEL, job.id);
            }
            button_hit=button_hit || rect_has(cui_last_rect(ui),mouse);
        }
        if(job.video[0]) cui_text(ui,job.video,.width=CUI_FILL,.color=CUI_COLOR_TEXT_SECONDARY);
        if(job.flags&16u){cui_text(ui,job.status,.color=CUI_COLOR_DANGER);}
        else if(job.flags&32u){cui_text(ui,job.status,.color=CUI_COLOR_WARNING);}
        else{cui_secondary(ui,job.status);}
        if (job.percent >= 0) {
            /* Keep the original green for strict GPU video processing.
               Warning = CPU/GPU mixture, danger = CPU video route. */
            cui_tone tone=CUI_TONE_NEUTRAL;
            switch(job.video_acceleration) {
                case 1: tone=CUI_TONE_SUCCESS; break;
                case 2: tone=CUI_TONE_WARNING; break;
                case 3: tone=CUI_TONE_DANGER; break;
            }
            uint32_t label=L_ENCODE_PASS;
            if(job.flags&128u){label=L_RETURN_PROGRESS;tone=CUI_TONE_NEUTRAL;}
            else if(job.flags&256u){label=L_VERIFY_PROGRESS;tone=CUI_TONE_NEUTRAL;}
            cui_progress(ui, (float)job.percent / 100.0f, .width = CUI_FILL,
                         .label = orca_label(label), .show_value = true,.tone=tone);
        }
    }
    if (!button_hit && !window->confirm_clear_all &&
        cui_mouse_clicked(ui,CUI_MOUSE_LEFT) && rect_has(viewport,mouse) && rect_has(bounds,mouse))
        row_click(ui,window,job.id);
    if (cui_mouse_clicked(ui,CUI_MOUSE_RIGHT) && rect_has(viewport,mouse) && rect_has(bounds,mouse))
        context_request(window,job.id);
    cui_pop_id(ui);
}

/* Shared resource handles remain valid for the life of the module. */
static int apply_window_icon(HWND hwnd) {
    if (!hwnd) return 0;
    HINSTANCE module = GetModuleHandleW(NULL);
    HICON big = (HICON)LoadImageW(module, MAKEINTRESOURCEW(101), IMAGE_ICON,
        GetSystemMetrics(SM_CXICON), GetSystemMetrics(SM_CYICON), LR_SHARED);
    HICON small_icon = (HICON)LoadImageW(module, MAKEINTRESOURCEW(101), IMAGE_ICON,
        GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON), LR_SHARED);
    if (!big || !small_icon) return 0;
    SendMessageW(hwnd, WM_SETICON, ICON_BIG, (LPARAM)big);
    SendMessageW(hwnd, WM_SETICON, ICON_SMALL, (LPARAM)small_icon);
    return SendMessageW(hwnd, WM_GETICON, ICON_BIG, 0) == (LRESULT)big &&
           SendMessageW(hwnd, WM_GETICON, ICON_SMALL, 0) == (LRESULT)small_icon;
}

static void close_advanced(window_state *w) {
    if (!w->advanced_app) return;
    cui_window_placement p;
    if (cui_app_placement(w->advanced_app,&p)) {
        orca_placement saved={p.x,p.y,p.width,p.height,p.state==CUI_WINDOW_MAXIMIZED,p.has_position};
        orca_save_placement(2,&saved);
    }
    cui_app_set_live_frame(w->advanced_app,NULL,NULL);
    cui_app_destroy(w->advanced_app);
    w->advanced_app=NULL;
    cui_request_redraw(cui_app_ui(w->main_app));
}
static int open_advanced(window_state *w) {
    if (w->advanced_app) {
        HWND hwnd=(HWND)cui_app_native_window(w->advanced_app);
        if(IsIconic(hwnd)) ShowWindow(hwnd,SW_RESTORE);
        SetForegroundWindow(hwnd);
        return 1;
    }
    // Reopen preserves the existing draft; a new window reads committed values.
    orca_get_directory(0,w->output_dir,sizeof(w->output_dir));
    w->output_mode=orca_get_output_mode();
    w->normal_same_name=orca_get_normal_same_name()==1;
    orca_get_directory(1,w->tools_dir,sizeof(w->tools_dir));
    orca_get_policy(&w->policy,0);
    orca_get_directory(2,w->archive_dir,sizeof(w->archive_dir));
    orca_get_archive(&w->archive_mode,&w->archive_same_name);
    w->retain_review=orca_get_retain_review()==1;
    w->parallel_index=orca_get_parallel_jobs()==1?0:1;
    w->advanced_error=0;
    orca_placement saved;
    cui_window_placement placement={0};
    if(orca_load_placement(2,&saved)==1){
        placement.x=saved.x;placement.y=saved.y;
        placement.width=saved.width;placement.height=saved.height;
        placement.state=saved.state?CUI_WINDOW_MAXIMIZED:CUI_WINDOW_NORMAL;
        placement.has_position=saved.has_position!=0;
    }
    cui_app_desc desc={.title=orca_label(L_ADVANCED),.width=720,.height=820,
        .min_width=540,.min_height=340,.theme=CUI_THEME_DARK,
        .renderer=CUI_RENDERER_SOFTWARE,.continuous=false,
        .placement=placement.width?&placement:NULL};
    w->advanced_app=cui_app_create(&desc);
    if(!w->advanced_app)return 0;
    HWND hwnd=(HWND)cui_app_native_window(w->advanced_app);
    DragAcceptFiles(hwnd,FALSE);
    apply_window_icon(hwnd);
    w->advanced_language=w->language;
    w->advanced_font_ok=load_system_cjk(cui_app_ui(w->advanced_app));
    cui_app_set_live_frame(w->advanced_app,advanced_frame,w);
    cui_request_redraw(cui_app_ui(w->main_app));
    return 1;
}
static void close_nvenc(window_state *w){
    if(!w->nvenc_app)return;
    cui_window_placement p;
    if(cui_app_placement(w->nvenc_app,&p)){
        orca_placement saved={p.x,p.y,p.width,p.height,p.state==CUI_WINDOW_MAXIMIZED,p.has_position};
        orca_save_placement(3,&saved);
    }
    cui_app_set_live_frame(w->nvenc_app,NULL,NULL);
    cui_app_destroy(w->nvenc_app);w->nvenc_app=NULL;
    cui_request_redraw(cui_app_ui(w->main_app));
}
static bool nvenc_draft(window_state *w,int i,int defaults){
    if(orca_get_nvenc(i,&w->nvenc[i],defaults)!=1)return false;
    snprintf(w->nvenc_limit[i],sizeof(w->nvenc_limit[i]),"%d",(int)w->nvenc[i].limit_mbps);
    return true;
}
static int open_nvenc(window_state *w){
    if(w->nvenc_app){
        HWND hwnd=(HWND)cui_app_native_window(w->nvenc_app);
        if(IsIconic(hwnd))ShowWindow(hwnd,SW_RESTORE);
        SetForegroundWindow(hwnd);return 1;
    }
    for(int i=0;i<3;i++)if(!nvenc_draft(w,i,0))return 0;
    w->nvenc_error=0;
    orca_placement saved;
    cui_window_placement p={0};
    if(orca_load_placement(3,&saved)==1){
        p.x=saved.x;p.y=saved.y;p.width=saved.width;p.height=saved.height;
        p.state=saved.state?CUI_WINDOW_MAXIMIZED:CUI_WINDOW_NORMAL;p.has_position=saved.has_position!=0;
    }
    cui_app_desc desc={.title=orca_label(L_NVENC_ADVANCED),.width=760,.height=860,
        .min_width=560,.min_height=340,.theme=CUI_THEME_DARK,.renderer=CUI_RENDERER_SOFTWARE,
        .continuous=false,.placement=p.width?&p:NULL};
    w->nvenc_app=cui_app_create(&desc);
    if(!w->nvenc_app)return 0;
    HWND hwnd=(HWND)cui_app_native_window(w->nvenc_app);
    DragAcceptFiles(hwnd,FALSE);apply_window_icon(hwnd);
    w->nvenc_language=w->language;
    w->nvenc_font_ok=load_system_cjk(cui_app_ui(w->nvenc_app));
    cui_app_set_live_frame(w->nvenc_app,nvenc_frame,w);
    cui_request_redraw(cui_app_ui(w->main_app));return 1;
}
/* Read only on an explicit menu action, on the UI thread. Copy the
   bounded UTF-16 text and release the clipboard before calling Rust. */
static int clipboard_submit(const wchar_t *text, size_t units) {
    if (!text || units > SHELL_MAX_UNITS) return orca_import_clipboard(NULL, 0);
    if (!units) return orca_import_clipboard("", 0);
    int bytes = WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, text,
                                    (int)units, NULL, 0, NULL, NULL);
    char *utf8 = bytes > 0 ? malloc((size_t)bytes) : NULL;
    int result;
    if (!utf8 || WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, text,
                      (int)units, utf8, bytes, NULL, NULL) != bytes)
        result = orca_import_clipboard(NULL, 0);
    else result = orca_import_clipboard(utf8, (size_t)bytes);
    free(utf8);
    return result;
}

static int clipboard_read(HWND hwnd) {
    wchar_t *copy = NULL;
    size_t units = 0;
    if (OpenClipboard(hwnd)) {
        HANDLE data = GetClipboardData(CF_UNICODETEXT);
        if (data) {
            SIZE_T bytes = GlobalSize(data);
            const wchar_t *wide = GlobalLock(data);
            if (wide) {
                size_t limit = bytes / sizeof(wchar_t);
                if (limit > SHELL_MAX_UNITS + 1u) limit = SHELL_MAX_UNITS + 1u;
                const wchar_t *end = wmemchr(wide, 0, limit);
                if (end) {
                    units = (size_t)(end - wide);
                    copy = malloc((units + 1) * sizeof(wchar_t));
                    if (copy) memcpy(copy, wide, (units + 1) * sizeof(wchar_t));
                }
                GlobalUnlock(data);
            }
        }
        CloseClipboard();
    }
    int result = clipboard_submit(copy, units);
    free(copy);
    return result;
}

/* Use the Windows SDK UUID definitions (uuid.lib), not hand-transcribed
   GUID bytes. No extra runtime or worker. */
static HRESULT taskbar_create(ITaskbarList3 **out){
    return CoCreateInstance(&CLSID_TaskbarList,NULL,CLSCTX_INPROC_SERVER,&IID_ITaskbarList3,(void**)out);
}
static void taskbar_release(window_state *w){
    if(w->taskbar){ITaskbarList3_Release(w->taskbar);w->taskbar=NULL;}
}
static void taskbar_disarm(window_state *w){
    if(w->taskbar_timer){KillTimer((HWND)cui_app_native_window(w->main_app),ORCA_TASKBAR_TIMER);w->taskbar_timer=false;}
}
static void taskbar_arm(window_state *w){
    if(!w->taskbar_timer)w->taskbar_timer=SetTimer((HWND)cui_app_native_window(w->main_app),ORCA_TASKBAR_TIMER,200,NULL)!=0;
}
static void taskbar_close(window_state *w){
    taskbar_disarm(w);
    if(w->taskbar){
        HWND hwnd=(HWND)cui_app_native_window(w->main_app);
        ITaskbarList3_SetProgressState(w->taskbar,hwnd,TBPF_NOPROGRESS);
    }
    taskbar_release(w);
    if(w->taskbar_com_owned)CoUninitialize();
    w->taskbar_com_owned=false;w->taskbar_com_ready=false;
}
static void taskbar_update(window_state *w,int32_t value){
    // Idle never initializes COM. Ignore optional shell failures, throttling
    // reconnection; TaskbarButtonCreated also refreshes after Explorer restart.
    if(value<0&&!w->taskbar&&w->taskbar_last<0)return;
    ULONGLONG now=GetTickCount64();
    // Reassert periodically even when progress is unchanged: Explorer can
    // recreate the button without any change to the encoding percentage.
    if(!w->taskbar_dirty&&value==w->taskbar_last&&(value<0||now<w->taskbar_refresh_at))return;
    if(now<w->taskbar_retry_at)return;
    HRESULT hr=S_OK;
    if(!w->taskbar_com_ready){
        hr=CoInitializeEx(NULL,COINIT_APARTMENTTHREADED);
        if(SUCCEEDED(hr)){w->taskbar_com_owned=true;w->taskbar_com_ready=true;}
        else if(hr==RPC_E_CHANGED_MODE){w->taskbar_com_ready=true;hr=S_OK;}
    }
    if(SUCCEEDED(hr)&&!w->taskbar){
        hr=taskbar_create(&w->taskbar);
        if(SUCCEEDED(hr))hr=ITaskbarList3_HrInit(w->taskbar);
    }
    if(SUCCEEDED(hr)&&w->taskbar){
        HWND hwnd=(HWND)cui_app_native_window(w->main_app);
        if(value<0)hr=ITaskbarList3_SetProgressState(w->taskbar,hwnd,TBPF_NOPROGRESS);
        else{
            // Explicit determinate green state followed by the fraction.
            hr=ITaskbarList3_SetProgressState(w->taskbar,hwnd,TBPF_NORMAL);
            if(SUCCEEDED(hr))hr=ITaskbarList3_SetProgressValue(w->taskbar,hwnd,(ULONGLONG)value,10000);
        }
    }
    if(FAILED(hr)){
        w->taskbar_error=hr;
        taskbar_release(w);w->taskbar_dirty=true;w->taskbar_retry_at=now+1000;
    }else{
        w->taskbar_error=S_OK;
        w->taskbar_last=value;w->taskbar_dirty=false;w->taskbar_retry_at=0;
        w->taskbar_refresh_at=now+1000;
    }
}
static void taskbar_tick(window_state *w){
    // COM may dispatch nested messages: do not recursively enter the bridge.
    if(w->taskbar_refreshing)return;
    w->taskbar_refreshing=true;
    if(w->taskbar_recreate){
        w->taskbar_recreate=false;taskbar_release(w);w->taskbar_dirty=true;w->taskbar_retry_at=0;
    }
    int32_t value=orca_taskbar_progress();
    taskbar_update(w,value);
    if(value>=0)taskbar_arm(w);
    else if(w->taskbar_last<0)taskbar_disarm(w);
    w->taskbar_refreshing=false;
}

static LRESULT CALLBACK main_proc(HWND hwnd,UINT msg,WPARAM wp,LPARAM lp) {
    window_state *w=(window_state*)GetPropW(hwnd,L"dotOrcA.window");
    if(w&&msg==WM_TIMER&&wp==ORCA_TASKBAR_TIMER){
        taskbar_tick(w);return 0;
    }
    if(w&&w->taskbar_created_msg&&msg==w->taskbar_created_msg){
        w->taskbar_dirty=true;w->taskbar_recreate=true;w->taskbar_retry_at=0;
        // Retry on the next timer tick after the new taskbar button is ready.
        taskbar_arm(w);
        cui_request_redraw(cui_app_ui(w->main_app));
    }
    if(w && msg==WM_COPYDATA) {
        if (!shell_receive((const COPYDATASTRUCT *)lp)) return 0;
        if (IsIconic(hwnd)) ShowWindow(hwnd, SW_RESTORE);
        SetForegroundWindow(hwnd);
        cui_request_redraw(cui_app_ui(w->main_app));
        PostMessageW(hwnd, WM_NULL, 0, 0);
        return 1;
    }
    if(w && msg==WM_SYSCOMMAND && (wp&0xfff0)==ORCA_CLIPBOARD) {
        w->clipboard_pending=true;
        cui_request_redraw(cui_app_ui(w->main_app));
        PostMessageW(hwnd, WM_NULL, 0, 0);
        return 0;
    }
    if(w&&msg==WM_SYSCOMMAND&&(wp&0xfff0)==ORCA_NVENC){
        w->nvenc_pending=true;
        cui_request_redraw(cui_app_ui(w->main_app));
        PostMessageW(hwnd,WM_NULL,0,0);return 0;
    }
    if(w && msg==WM_SYSCOMMAND && (wp&0xfff0)==ORCA_ADVANCED) {
        // Open only after the main frame finishes, not inside WndProc.
        w->advanced_pending=true;
        cui_request_redraw(cui_app_ui(w->main_app));
        PostMessageW(hwnd,WM_NULL,0,0);
        return 0;
    }
    return w && w->old_proc?CallWindowProcW(w->old_proc,hwnd,msg,wp,lp):DefWindowProcW(hwnd,msg,wp,lp);
}
static void install_advanced(window_state *w) {
    HWND hwnd=(HWND)cui_app_native_window(w->main_app);
    w->taskbar_created_msg=RegisterWindowMessageW(L"TaskbarButtonCreated");
    w->taskbar_last=-1;w->taskbar_dirty=true;
    SetPropW(hwnd,L"dotOrcA.window",w);
    w->old_proc=(WNDPROC)SetWindowLongPtrW(hwnd,GWLP_WNDPROC,(LONG_PTR)main_proc);
    HMENU menu=GetSystemMenu(hwnd,FALSE);
    wchar_t title[128];
    MultiByteToWideChar(CP_UTF8,0,orca_label(L_ADVANCED),-1,title,128);
    InsertMenuW(menu,SC_CLOSE,MF_BYCOMMAND|MF_STRING,ORCA_ADVANCED,title);
    MultiByteToWideChar(CP_UTF8,0,orca_label(L_NVENC_ADVANCED),-1,title,128);
    InsertMenuW(menu,SC_CLOSE,MF_BYCOMMAND|MF_STRING,ORCA_NVENC,title);
    MultiByteToWideChar(CP_UTF8,0,orca_label(L_CLIPBOARD_IMPORT),-1,title,128);
    InsertMenuW(menu,SC_CLOSE,MF_BYCOMMAND|MF_STRING,ORCA_CLIPBOARD,title);
}
static void update_advanced_menu(window_state *w) {
    HWND hwnd=(HWND)cui_app_native_window(w->main_app);
    wchar_t title[128];
    MultiByteToWideChar(CP_UTF8,0,orca_label(L_ADVANCED),-1,title,128);
    ModifyMenuW(GetSystemMenu(hwnd,FALSE),ORCA_ADVANCED,MF_BYCOMMAND|MF_STRING,ORCA_ADVANCED,title);
    MultiByteToWideChar(CP_UTF8,0,orca_label(L_NVENC_ADVANCED),-1,title,128);
    ModifyMenuW(GetSystemMenu(hwnd,FALSE),ORCA_NVENC,MF_BYCOMMAND|MF_STRING,ORCA_NVENC,title);
    MultiByteToWideChar(CP_UTF8,0,orca_label(L_CLIPBOARD_IMPORT),-1,title,128);
    ModifyMenuW(GetSystemMenu(hwnd,FALSE),ORCA_CLIPBOARD,MF_BYCOMMAND|MF_STRING,ORCA_CLIPBOARD,title);
}
static void browse_directory(window_state *w,char *path,size_t cap) {
    BROWSEINFOW info={0};info.hwndOwner=(HWND)cui_app_native_window(w->advanced_app?w->advanced_app:w->main_app);
    info.ulFlags=BIF_RETURNONLYFSDIRS;
    LPITEMIDLIST id=SHBrowseForFolderW(&info);
    if(!id)return;
    wchar_t dir[MAX_PATH];
    if(SHGetPathFromIDListW(id,dir))WideCharToMultiByte(CP_UTF8,0,dir,-1,path,(int)cap,NULL,NULL);
    CoTaskMemFree(id);
}
/* Separate native HWND; scroll settings only, not the footer. */
static void tick_advanced(window_state *window) {
    if(window->advanced_pending){
        window->advanced_pending=false;
        if(!open_advanced(window))window->callback_error=1;
    }
    if(!window->advanced_app)return;
    if(!cui_app_frame(window->advanced_app)){
        close_advanced(window);return;
    }
    advanced_frame(cui_app_ui(window->advanced_app),window);
    cui_end_frame(cui_app_ui(window->advanced_app));
}
static void advanced_frame(cui_ctx *ui,void *user){
    window_state *window=user;
    cui_app_set_live_frame_blocked(true);
    if(window->advanced_language!=window->language){
        window->advanced_language=window->language;
        cui_app_set_title(window->advanced_app,orca_label(L_ADVANCED));
    }
    cui_column(ui,.width=CUI_FILL,.height=CUI_FILL,.pad=16,.gap=10,.bg=CUI_COLOR_BACKGROUND){
        cui_heading(ui,orca_label(L_ADVANCED),1);
        if(!window->advanced_font_ok)cui_secondary(ui,orca_label(L_FONT_ERROR));
        cui_scroll(ui,.id="advanced-scroll",.width=CUI_FILL,.height=CUI_FILL,.gap=10){
            cui_text(ui,orca_label(L_DIR_GROUP),.font=CUI_FONT_MEDIUM,.color=CUI_COLOR_ACCENT);
            const char *output_dirs[]={orca_label(L_PORTABLE_OUTPUT),orca_label(L_ARCHIVE_SOURCE),orca_label(L_ARCHIVE_CUSTOM)};
            cui_select(ui,"output-directory-mode",output_dirs,3,&window->output_mode,.label=orca_label(L_OUTPUT_DIR),.width=CUI_FILL);
            if(window->output_mode==2){
                cui_row(ui,.width=CUI_FILL,.gap=8) {
                    cui_input(ui,"output-dir",window->output_dir,sizeof(window->output_dir),.width=CUI_FILL);
                    if(cui_button(ui,orca_label(L_BROWSE)))browse_directory(window,window->output_dir,sizeof(window->output_dir));
                }
            }
            bool normal_same_name=window->normal_same_name!=0;
            if(cui_checkbox(ui,orca_label(L_NORMAL_SAME_NAME),&normal_same_name))window->normal_same_name=normal_same_name?1:0;
            cui_secondary(ui,orca_label(L_NORMAL_SAME_NAME_HELP));
            cui_text(ui,orca_label(L_TOOLS_DIR));
            cui_row(ui,.width=CUI_FILL,.gap=8) {
                cui_input(ui,"tools-dir",window->tools_dir,sizeof(window->tools_dir),.width=CUI_FILL,.placeholder=orca_label(L_TOOLS_HINT));
                cui_push_id_int(ui,1);
                if(cui_button(ui,orca_label(L_BROWSE)))browse_directory(window,window->tools_dir,sizeof(window->tools_dir));
                cui_pop_id(ui);
            }
            cui_separator(ui);
            cui_text(ui,orca_label(L_POLICY_GROUP),.font=CUI_FONT_MEDIUM,.color=CUI_COLOR_ACCENT);
            const char *parallel_choices[]={"1","2"};
            cui_select(ui,"parallel-jobs",parallel_choices,2,&window->parallel_index,.label=orca_label(L_PARALLEL_JOBS),.width=CUI_FILL);
            cui_secondary(ui,orca_label(L_PARALLEL_HELP));
            cui_row(ui,.width=CUI_FILL,.gap=12) {
                cui_input(ui,"video-budget",window->policy.budget,sizeof(window->policy.budget),
                    .label=orca_label(L_VIDEO_BUDGET),.suffix="%",.width=CUI_FILL);
                cui_input(ui,"peak-rate",window->policy.peak,sizeof(window->policy.peak),
                    .label=orca_label(L_PEAK),.suffix="%",.width=CUI_FILL);
            }
            cui_row(ui,.width=CUI_FILL,.gap=12) {
                cui_input(ui,"vbv",window->policy.vbv,sizeof(window->policy.vbv),
                    .label=orca_label(L_VBV),.suffix="%",.width=CUI_FILL);
                cui_input(ui,"retry-limit",window->policy.retry,sizeof(window->policy.retry),
                    .label=orca_label(L_RETRY_LIMIT),.suffix=orca_label(L_MINUTES),.width=CUI_FILL);
            }
            cui_secondary(ui,orca_label(L_RETRY_HELP));
            bool allow_bpp=window->policy.bpp!=0;
            if(cui_checkbox(ui,orca_label(L_BPP),&allow_bpp))window->policy.bpp=allow_bpp?1:0;
            cui_secondary(ui,orca_label(L_BPP_HELP));
            bool recover=window->policy.recover!=0;
            if(cui_checkbox(ui,orca_label(L_RECOVER),&recover))window->policy.recover=recover?1:0;
            cui_secondary(ui,orca_label(L_RECOVER_HELP));
            bool web_optimize=window->policy.web_optimize!=0;
            if(cui_checkbox(ui,orca_label(L_WEB_OPTIMIZE),&web_optimize))window->policy.web_optimize=web_optimize?1:0;
            cui_secondary(ui,orca_label(L_WEB_OPTIMIZE_HELP));
            cui_separator(ui);
            bool retain_review=window->retain_review!=0;
            if(cui_checkbox(ui,orca_label(L_RETAIN_REVIEW),&retain_review))window->retain_review=retain_review?1:0;
            cui_secondary(ui,orca_label(L_RETAIN_REVIEW_HELP));
            cui_separator(ui);
            cui_text(ui,orca_label(L_ARCHIVE_GROUP),.font=CUI_FONT_MEDIUM,.color=CUI_COLOR_ACCENT);
            const char *archive_dirs[]={orca_label(L_ARCHIVE_GLOBAL),orca_label(L_ARCHIVE_SOURCE),orca_label(L_ARCHIVE_CUSTOM)};
            cui_select(ui,"archive-directory-mode",archive_dirs,3,&window->archive_mode,.label=orca_label(L_ARCHIVE_DIRECTORY),.width=CUI_FILL);
            if(window->archive_mode==2){
                cui_row(ui,.width=CUI_FILL,.gap=8){
                    cui_input(ui,"archive-directory",window->archive_dir,sizeof(window->archive_dir),.width=CUI_FILL);
                    cui_push_id_int(ui,2);
                    if(cui_button(ui,orca_label(L_BROWSE)))browse_directory(window,window->archive_dir,sizeof(window->archive_dir));
                    cui_pop_id(ui);
                }
            }
            bool same_name=window->archive_same_name!=0;
            if(cui_checkbox(ui,orca_label(L_ARCHIVE_SAME_NAME),&same_name))window->archive_same_name=same_name?1:0;
            cui_secondary(ui,orca_label(L_ARCHIVE_SAME_NAME_HELP));
        }
            if(window->advanced_error)
                cui_text(ui,orca_label(window->advanced_error==2?L_POLICY_ERROR:window->advanced_error==3?L_SAVE_ERROR:L_DIR_ERROR),.color=CUI_COLOR_DANGER,.width=CUI_FILL);
        cui_row(ui,.width=CUI_FILL,.gap=8){
                if(cui_button(ui,orca_label(L_DEFAULTS))) {
                    orca_get_policy(&window->policy,1);
                    window->output_dir[0]=0;window->tools_dir[0]=0;window->archive_dir[0]=0;
                    window->archive_mode=1;window->archive_same_name=0;window->retain_review=1;window->parallel_index=1;window->output_mode=0;window->normal_same_name=0;
                    window->advanced_error=0;
                    cui_request_redraw(ui);
                }
                if(cui_button(ui,orca_label(L_CANCEL)))cui_app_quit(window->advanced_app);
                if(cui_button(ui,orca_label(L_SAVE),.variant=CUI_BUTTON_PRIMARY)) {
                    int result=orca_set_advanced(window->output_dir,strlen(window->output_dir),window->tools_dir,strlen(window->tools_dir),&window->policy,window->archive_mode,window->archive_dir,strlen(window->archive_dir),window->archive_same_name,window->retain_review,window->parallel_index+1,window->output_mode,window->normal_same_name);
                    if(result==1){cui_request_redraw(cui_app_ui(window->main_app));cui_app_quit(window->advanced_app);}
                    else window->advanced_error=result==2?2:result==3?3:1;
                }
        }
    }
    cui_request_wakeup(ui,0.001f);
    cui_app_set_live_frame_blocked(false);
}

static bool nvenc_collect(window_state *w,orca_nvenc out[3]){
    for(int i=0;i<3;i++){
        const char *s=w->nvenc_limit[i];
        if(!*s||strspn(s,"0123456789")!=strlen(s)||strlen(s)>5)return false;
        long n=strtol(s,NULL,10);
        if(n<1||n>10000)return false;
        out[i]=w->nvenc[i];out[i].limit_mbps=(int32_t)n;
    }
    return true;
}
static void tick_nvenc(window_state *w){
    if(w->nvenc_pending){w->nvenc_pending=false;if(!open_nvenc(w))w->callback_error=1;}
    if(!w->nvenc_app)return;
    if(!cui_app_frame(w->nvenc_app)){close_nvenc(w);return;}
    nvenc_frame(cui_app_ui(w->nvenc_app),w);
    cui_end_frame(cui_app_ui(w->nvenc_app));
}
static void nvenc_frame(cui_ctx *ui,void *user){
    window_state *w=user;
    cui_app_set_live_frame_blocked(true);
    if(w->nvenc_language!=w->language){w->nvenc_language=w->language;cui_app_set_title(w->nvenc_app,orca_label(L_NVENC_ADVANCED));}
    const char *auto_text=orca_label(L_NVENC_AUTO),*off=orca_label(L_NVENC_OFF);
    const char *multipass[]={orca_label(L_NVENC_QUARTER),off,orca_label(L_NVENC_FULL)};
    const char *b_frames[]={auto_text,"0","1","2","3","4"};
    const char *b_ref[]={auto_text,off,orca_label(L_NVENC_MIDDLE)};
    const char *lookahead[]={auto_text,off,"8","16","24","32"};
    const char *spatial[]={off,"1","2","3","4","5","6","7","8","9","10","11","12","13","14","15"};
    const char *temporal[]={auto_text,off,orca_label(L_NVENC_ON)};
    static const char *codecs[]={"AV1 · NVENC","HEVC · NVENC","H264 · NVENC"};
    cui_column(ui,.width=CUI_FILL,.height=CUI_FILL,.pad=16,.gap=10,.bg=CUI_COLOR_BACKGROUND){
        cui_heading(ui,orca_label(L_NVENC_ADVANCED),1);
        if(!w->nvenc_font_ok)cui_secondary(ui,orca_label(L_FONT_ERROR));
        cui_scroll(ui,.id="nvenc-scroll",.width=CUI_FILL,.height=CUI_FILL,.gap=12){
            for(int i=0;i<3;i++){
                cui_push_id_int(ui,i);
                orca_nvenc *p=&w->nvenc[i];
                cui_row(ui,.width=CUI_FILL,.gap=8){
                    cui_text(ui,codecs[i],.width=CUI_FILL,.font=CUI_FONT_MEDIUM,.color=CUI_COLOR_ACCENT);
                    if(cui_button(ui,orca_label(L_DEFAULTS))){nvenc_draft(w,i,1);w->nvenc_error=0;}
                }
                cui_row(ui,.width=CUI_FILL,.gap=12){
                    cui_select(ui,"multipass",multipass,3,&p->multipass,.label=orca_label(L_NVENC_MULTIPASS),.width=CUI_FILL);
                    cui_select(ui,"bframes",b_frames,6,&p->b_frames,.label=orca_label(L_NVENC_BFRAMES),.width=CUI_FILL);
                }
                cui_row(ui,.width=CUI_FILL,.gap=12){
                    cui_select(ui,"bref",b_ref,3,&p->b_reference,.label=orca_label(L_NVENC_BREF),.width=CUI_FILL);
                    cui_select(ui,"lookahead",lookahead,6,&p->lookahead,.label=orca_label(L_NVENC_LOOKAHEAD),.width=CUI_FILL);
                }
                cui_row(ui,.width=CUI_FILL,.gap=12){
                    cui_select(ui,"spatial",spatial,16,&p->spatial_aq,.label=orca_label(L_NVENC_SAQ),.width=CUI_FILL);
                    cui_select(ui,"temporal",temporal,3,&p->temporal_aq,.label=orca_label(L_NVENC_TAQ),.width=CUI_FILL);
                }
                cui_row(ui,.width=CUI_FILL,.gap=12){
                    bool limit=p->limit_enabled!=0;
                    if(cui_checkbox(ui,orca_label(L_NVENC_CAP),&limit))p->limit_enabled=limit?1:0;
                    cui_input(ui,"limit",w->nvenc_limit[i],sizeof(w->nvenc_limit[i]),.width=CUI_FILL,.suffix="Mbps");
                }
                if(i!=2)cui_separator(ui);
                cui_pop_id(ui);
            }
            cui_secondary(ui,orca_label(L_NVENC_HELP));
        }
        if(w->nvenc_error)cui_text(ui,orca_label(w->nvenc_error==2?L_SAVE_ERROR:L_NVENC_INVALID),.color=CUI_COLOR_DANGER,.width=CUI_FILL);
        cui_row(ui,.width=CUI_FILL,.gap=8){
            if(cui_button(ui,orca_label(L_CANCEL)))cui_app_quit(w->nvenc_app);
            if(cui_button(ui,orca_label(L_SAVE),.variant=CUI_BUTTON_PRIMARY)){
                orca_nvenc profiles[3];
                int result=nvenc_collect(w,profiles)?orca_set_nvenc(profiles,3):0;
                if(result==1)cui_app_quit(w->nvenc_app);else w->nvenc_error=result==2?2:1;
            }
        }
    }
    cui_request_wakeup(ui,0.001f);
    cui_app_set_live_frame_blocked(false);
}

static void frame(cui_ctx *ui, void *user) {
    cui_app_set_live_frame_blocked(true);
    const char *modes[] = { orca_label(L_FIXED), orca_label(L_PERCENT), orca_label(L_ARCHIVE) };
    const char *languages[] = { orca_label(L_ENGLISH), orca_label(L_CHINESE) };
    static const char *codecs[] = { "H264", "HEVC", "AV1" };
    static const char *resolutions[] = { "3840 px", "2560 px", "1920 px", "1280 px" };
    const char *frame_rates[] = { orca_label(L_ORIGINAL_FPS), "60 fps", "30 fps", "24 fps" };
    window_state *window = (window_state *)user;
    if (!window->icon_tried) {
        window->icon_tried = 1;
        apply_window_icon((HWND)cui_app_native_window(window->main_app));
    }
    if (window->font_pending && !window->font_tried) {
        window->font_tried = 1;
        window->font_ok = load_system_cjk(ui);
    } else if (!window->font_pending) {
        window->font_pending = 1;
        cui_request_wakeup(ui, 0.05f);
    }

    if (!window->confirm_clear_all && !window->confirm_archive_delete && !window->confirm_review_batch) {
        collect_drop(ui, window);
        shell_drain(window);
        if (window->clipboard_pending) {
            window->clipboard_pending=false;
            window->callback_error=clipboard_read((HWND)cui_app_native_window(window->main_app)) < 0;
        }
    }
    uint32_t count = 0;
    char status[768] = {0};
    int busy = orca_frame(status, sizeof(status), &count);
    orca_queue_summary summary={0};
    char notice[768]={0};
    if(busy>=0&&orca_summary(&summary,sizeof(summary),notice,sizeof(notice))!=1)busy=-1;
    if(!count)window->result_filter=0;
    // The timer is authoritative, including minimized windows. The main
    // frame supplies a fallback when SetTimer is unavailable.
    if(window->old_proc&&busy>=0&&!window->taskbar_timer)taskbar_tick(window);
    if(FAILED(window->taskbar_error)){
        size_t used=strlen(notice);
        if(used<sizeof(notice))snprintf(notice+used,sizeof(notice)-used," | Taskbar HRESULT 0x%08lX",(unsigned long)window->taskbar_error);
    }
    int delete_count=orca_archive_delete_count();
    int review_count=orca_warning_batch_count();
    cui_column(ui, .width = CUI_FILL, .height = CUI_FILL, .pad = 20, .gap = 12,
               .bg = CUI_COLOR_BACKGROUND) {
        cui_row(ui,.width=CUI_FILL,.gap=12) {
            cui_column(ui,.width=CUI_FILL) { cui_heading(ui,"dotOrcA",1); }
            if (cui_select(ui,"language",languages,2,&window->language,.label=orca_label(L_LANG),.width=CUI_PX(156))) {
                orca_set_language(window->language);
                if(window->old_proc)update_advanced_menu(window);
                cui_request_redraw(ui);
            }
        }
        cui_row(ui, .width = CUI_FILL, .gap = 12) {
            cui_select(ui, "target-mode", modes, 3, &window->target_mode,
                       .label = orca_label(L_CAP_MODE), .width = CUI_FILL);
            if (window->target_mode == 0) {
                cui_input(ui, "mib", window->mib, sizeof(window->mib),
                          .label = orca_label(L_CAP_FILE), .suffix = "MiB", .width = CUI_FILL);
            } else if(window->target_mode==1) {
                cui_input(ui, "percent", window->percent, sizeof(window->percent),
                          .label = orca_label(L_OUTPUT_SOURCE), .suffix = "%", .width = CUI_FILL);
            } else {
                const char *auto_mode[]={orca_label(L_AUTO)};
                int only=0;
                cui_select(ui,"archive-auto",auto_mode,1,&only,.label=orca_label(L_OUTPUT_SOURCE),.width=CUI_FILL);
            }
            if(window->target_mode==2){
                const char *archive_codec[]={"AV1"};
                int only=0;
                cui_select(ui,"archive-codec",archive_codec,1,&only,.label=orca_label(L_CODEC),.width=CUI_FILL);
            }else{
                cui_select(ui, "codec", codecs, 3, &window->codec,
                           .label = orca_label(L_CODEC), .width = CUI_FILL);
            }
            cui_select(ui, "max-edge", resolutions, 4, &window->resolution,
                       .label = orca_label(L_MAX_EDGE), .width = CUI_FILL);
            cui_select(ui, "max-fps", frame_rates, 4, &window->fps,
                       .label = orca_label(L_MAX_FPS), .width = CUI_FILL);
        }
        cui_secondary(ui, window->target_mode == 0
            ? orca_label(L_FIXED_HELP)
            : (window->target_mode==1?orca_label(L_PERCENT_HELP):orca_label(L_ARCHIVE_HELP)));
        cui_column(ui, .width = CUI_FILL, .pad = 10, .bg = CUI_COLOR_SURFACE_RAISED) {
            cui_text(ui, orca_label(L_DROP));
        }
        if (window->font_tried && !window->font_ok) {
            cui_secondary(ui, orca_label(L_FONT_ERROR));
        }
        cui_rect viewport=cui_get_rect(ui,cui_make_id(ui,"queue"));
        window->row_click_seen=false;
        cui_scroll(ui, .id = "queue", .width = CUI_FILL, .height = CUI_FILL, .gap = 8) {
            uint32_t visible=0;
            for (uint32_t i = 0; i < count; ++i){
                int match=orca_row_matches(i,window->result_filter);
                if(match<0){window->callback_error=1;continue;}
                if(match){draw_job(ui,window,i,viewport);++visible;}
            }
            if(window->result_filter&&!visible)cui_secondary(ui,orca_label(L_FILTER_EMPTY));
        }
        if(cui_mouse_clicked(ui,CUI_MOUSE_RIGHT) && !window->context_pending &&
            rect_has(viewport,cui_mouse_pos(ui))) context_request(window,0);
        if(cui_mouse_clicked(ui,CUI_MOUSE_LEFT) && !window->row_click_seen) window->last_row_click=0;
        if(busy<0||window->callback_error)cui_text(ui,orca_label(L_QUEUE_ERROR),.width=CUI_FILL,.color=CUI_COLOR_DANGER);
        else{
            char label[96];
            cui_row(ui,.width=CUI_FILL,.gap=2){
                snprintf(label,sizeof(label),orca_label(L_FILTER_ALL),summary.finished,summary.total);
                result_filter_button(ui,window,0,label,CUI_COLOR_FOREGROUND);
                snprintf(label,sizeof(label),orca_label(L_FILTER_SLOTS),summary.slots);
                cui_text(ui,label,.color=CUI_COLOR_TEXT_SECONDARY);
                snprintf(label,sizeof(label),orca_label(L_FILTER_SAVED),summary.saved);
                result_filter_button(ui,window,1,label,CUI_COLOR_SUCCESS);
                snprintf(label,sizeof(label),orca_label(L_FILTER_WARNING),summary.warnings);
                result_filter_button(ui,window,2,label,CUI_COLOR_WARNING);
                snprintf(label,sizeof(label),orca_label(L_FILTER_SKIPPED),summary.skipped);
                result_filter_button(ui,window,3,label,CUI_COLOR_INFO);
                snprintf(label,sizeof(label),orca_label(L_FILTER_FAILED),summary.failed);
                result_filter_button(ui,window,4,label,CUI_COLOR_DANGER);
                snprintf(label,sizeof(label),orca_label(L_FILTER_CANCELLED),summary.cancelled);
                result_filter_button(ui,window,5,label,CUI_COLOR_TEXT_MUTED);
                char space[128];
                if(archive_space_label(window->target_mode,&summary,space,sizeof(space)))
                    cui_text(ui,space,.width=CUI_FILL,.align=CUI_TEXT_RIGHT,.nowrap=true,.tabular=true,.color=CUI_COLOR_TEXT_SECONDARY);
            }
            if(notice[0])cui_text(ui,notice,.width=CUI_FILL,.color=CUI_COLOR_TEXT_SECONDARY);
        }
        cui_row(ui, .width = CUI_FILL, .gap = 8) {
            if (cui_button(ui, orca_label(L_START), .variant = CUI_BUTTON_PRIMARY, .disabled = !count||delete_count<0)) {
                const char *value = window->target_mode == 0 ? window->mib : window->percent;
                int32_t started=orca_start(value, strlen(value), window->target_mode,
                    window->codec, edges[window->resolution], window->fps);
                window->callback_error = started < 0;
                if(started==1&&window->old_proc){
                    // Do not wait for a UI frame after the first file skips.
                    taskbar_tick(window);
                }
                cui_request_redraw(ui);
            }
            if (cui_button(ui, orca_label(L_CANCEL_ALL), .disabled = !count)) action(ui, window, CANCEL, 0);
            if (cui_button(ui, orca_label(L_CLEAR_FINISHED), .disabled = !count||delete_count<0)) {
                action(ui, window, CLEAR_FINISHED, 0);
            }
            if (cui_button(ui, orca_label(L_CLEAR_ALL), .disabled = !count||delete_count<0)) {
                window->confirm_clear_all = true;
                cui_request_redraw(ui);
            }
            if(review_count>0){
                if(cui_button(ui,orca_label(L_REVIEW_BATCH))){
                    window->review_batch_count=review_count;window->confirm_review_batch=true;cui_request_redraw(ui);
                }
            }
            if(window->target_mode==2||delete_count!=0){
                if(cui_button(ui,orca_label(L_ARCHIVE_DELETE),.disabled=delete_count<=0)){
                    window->confirm_archive_delete=true;cui_request_redraw(ui);
                }
            }
        }
    }
    if(window->confirm_review_replace){
        cui_dialog(ui,orca_label(L_REVIEW_REPLACE),&window->confirm_review_replace,.width=560,.description=orca_label(L_REVIEW_CONFIRM)){
            cui_text(ui,window->review_name,.width=CUI_FILL);
            cui_text(ui,orca_label(L_REVIEW_WARNING),.width=CUI_FILL);
            cui_dialog_footer(ui){
                if(cui_button(ui,orca_label(L_KEEP))){window->confirm_review_replace=false;cui_request_redraw(ui);}
                if(cui_button(ui,orca_label(L_REVIEW_REPLACE),.variant=CUI_BUTTON_PRIMARY)){
                    window->confirm_review_replace=false;action(ui,window,REVIEW_REPLACE,window->review_id);
                }
            }
        }
    }
    if(window->confirm_review_batch){
        char warning[512];
        snprintf(warning,sizeof(warning),orca_label(L_REVIEW_BATCH_WARNING),window->review_batch_count);
        cui_dialog(ui,orca_label(L_REVIEW_BATCH),&window->confirm_review_batch,.width=560,.description=orca_label(L_REVIEW_BATCH_CONFIRM)){
            cui_text(ui,warning,.width=CUI_FILL);
            cui_dialog_footer(ui){
                if(cui_button(ui,orca_label(L_KEEP))){window->confirm_review_batch=false;cui_request_redraw(ui);}
                if(cui_button(ui,orca_label(L_REVIEW_BATCH),.variant=CUI_BUTTON_PRIMARY,.disabled=review_count!=window->review_batch_count)){
                    window->confirm_review_batch=false;action(ui,window,REVIEW_BATCH,(uint32_t)window->review_batch_count);
                }
            }
        }
    }
    if(window->confirm_archive_delete){
        char warning[512];
        snprintf(warning,sizeof(warning),orca_label(L_ARCHIVE_DELETE_WARNING),delete_count>0?delete_count:0);
        cui_dialog(ui,orca_label(L_ARCHIVE_DELETE),&window->confirm_archive_delete,
                   .width=480,.description=orca_label(L_ARCHIVE_DELETE_CONFIRM)){
            cui_text(ui,warning,.width=CUI_FILL);
            cui_dialog_footer(ui){
                if(cui_button(ui,orca_label(L_KEEP))){window->confirm_archive_delete=false;cui_request_redraw(ui);}
                if(cui_button(ui,orca_label(L_ARCHIVE_DELETE),.variant=CUI_BUTTON_PRIMARY,.disabled=delete_count<=0)){
                    window->confirm_archive_delete=false;action(ui,window,ARCHIVE_DELETE,0);
                }
            }
        }
    }
    if (window->confirm_clear_all) {
        cui_dialog(ui, orca_label(L_CLEAR_ALL), &window->confirm_clear_all,
                   .width = 440, .description = orca_label(L_CLEAR_CONFIRM)) {
            cui_text(ui, orca_label(L_CLEAR_SAFE), .width = CUI_FILL);
            cui_dialog_footer(ui) {
                if (cui_button(ui, orca_label(L_KEEP))) {
                    window->confirm_clear_all = false;
                    cui_request_redraw(ui);
                }
                if (cui_button(ui, orca_label(L_CLEAR_ALL), .variant = CUI_BUTTON_PRIMARY)) {
                    window->confirm_clear_all = false;
                    close_detail(window);
                    action(ui, window, CLEAR_ALL, 0);
                }
            }
        }
    }
    if(window->advanced_app||window->advanced_pending||window->nvenc_app||window->nvenc_pending)cui_request_wakeup(ui,0.02f);
    else if (busy > 0 || window->detail || (!window->taskbar_timer&&window->taskbar_dirty&&window->taskbar_last>=0)) cui_request_wakeup(ui, 0.1f);
    cui_app_set_live_frame_blocked(false);
}

static cui_app_desc description(void) {
    _putenv_s("CUI_RENDERER", "software");
    return (cui_app_desc){
        .title = "dotOrcA v" DOTORCA_VERSION, .width = 880, .height = 640,
        .theme = CUI_THEME_DARK, .renderer = CUI_RENDERER_SOFTWARE, .continuous = false
    };
}

void orca_shell_shutdown(void) { shell_stop(); }
void orca_review_save_error(void){
    wchar_t message[512]={0};
    MultiByteToWideChar(CP_UTF8,0,orca_label(L_RETAIN_REVIEW_ERROR),-1,message,512);
    MessageBoxW(NULL,message,L"dotOrcA",MB_OK|MB_ICONERROR);
}

int orca_cui_run(void) {
    int launch = shell_start(1);
    if (launch <= 0) {
        if (launch < 0) shell_error();
        return launch < 0 ? 1 : 0;
    }
    window_state window = { .mib = "100", .percent = "50", .codec = 1, .resolution = 0 };
    cui_app_desc desc = description();
    window.language=orca_ui_init(PRIMARYLANGID(GetUserDefaultUILanguage()) == LANG_CHINESE) == 1;
    orca_settings saved_settings;
    if(orca_load_settings(&saved_settings)==1){
        memcpy(window.mib,saved_settings.mib,sizeof(window.mib));
        memcpy(window.percent,saved_settings.percent,sizeof(window.percent));
        window.target_mode=saved_settings.mode;window.codec=saved_settings.codec;window.resolution=saved_settings.resolution;window.fps=saved_settings.fps;
    }
    orca_placement saved;
    cui_window_placement placement={0};
    if(orca_load_placement(0,&saved)==1){
        placement.x=saved.x;placement.y=saved.y;placement.width=saved.width;placement.height=saved.height;
        placement.state=saved.state?CUI_WINDOW_MAXIMIZED:CUI_WINDOW_NORMAL;placement.has_position=saved.has_position!=0;
        desc.placement=&placement;
    }
    window.main_app=cui_app_create(&desc);
    if (!window.main_app) { shell_stop(); return 1; }
    install_advanced(&window);
    HWND shell_hwnd = (HWND)cui_app_native_window(window.main_app);
    if (!window.old_proc || !shell_mark(shell_hwnd)) {
        if (window.old_proc) SetWindowLongPtrW(shell_hwnd,GWLP_WNDPROC,(LONG_PTR)window.old_proc);
        RemovePropW(shell_hwnd,L"dotOrcA.window");
        cui_app_destroy(window.main_app);
        shell_stop(); shell_error(); return 1;
    }
    cui_app_set_live_frame(window.main_app,frame,&window);
    while (cui_app_frame(window.main_app)) {
        frame(cui_app_ui(window.main_app),&window);
        cui_end_frame(cui_app_ui(window.main_app));
        tick_context(&window);
        tick_detail(&window);
        tick_advanced(&window);
        tick_nvenc(&window);
    }
    RemovePropW(shell_hwnd, shell_property);
    close_nvenc(&window);
    close_advanced(&window);
    close_detail(&window);
    cui_window_placement pos;
    if(cui_app_placement(window.main_app,&pos)){
        orca_placement v={pos.x,pos.y,pos.width,pos.height,pos.state==CUI_WINDOW_MAXIMIZED,pos.has_position};
        orca_save_placement(0,&v);
    }
    orca_settings v={0};
    memcpy(v.mib,window.mib,sizeof(v.mib));memcpy(v.percent,window.percent,sizeof(v.percent));
    v.mode=window.target_mode;v.codec=window.codec;v.resolution=window.resolution;v.fps=window.fps;
    orca_save_settings(&v);
    taskbar_close(&window);
    HWND hwnd=(HWND)cui_app_native_window(window.main_app);
    if(window.old_proc)SetWindowLongPtrW(hwnd,GWLP_WNDPROC,(LONG_PTR)window.old_proc);
    RemovePropW(hwnd,L"dotOrcA.window");
    cui_app_set_live_frame(window.main_app,NULL,NULL);
    cui_app_destroy(window.main_app);
    return 0;
}

/* Exercise the same Win32 UTF-16 WM_DROPFILES handler and CUI callback
   used by Explorer. The files need not exist for admission to the queue. */
static int post_test_drop(HWND hwnd) {
    static const wchar_t names[] =
        L"C:\\Test & ( ) ^ % !\\小K 的鹅腿坟场 & (黑洞) ^ % !.avi\0"
        L"C:\\Test & ( ) ^ % !\\-movie \xD83C" L"\xDFAC.mp4\0";
    HGLOBAL payload = GlobalAlloc(GHND, sizeof(DROPFILES) + sizeof(names));
    if (!payload) return 0;
    DROPFILES *drop = (DROPFILES *)GlobalLock(payload);
    if (!drop) { GlobalFree(payload); return 0; }
    drop->pFiles = sizeof(DROPFILES);
    drop->pt.x = 30;
    drop->pt.y = 30;
    drop->fWide = TRUE;
    memcpy((char *)drop + sizeof(DROPFILES), names, sizeof(names));
    GlobalUnlock(payload);
    if (!PostMessageW(hwnd, WM_DROPFILES, (WPARAM)payload, 0)) {
        GlobalFree(payload);
        return 0;
    }
    return 1;
}

/* Use a known normal-sized client area: hosted Windows desktops may
   cap an initially tall detail/settings window at the monitor's work area.
   Do not depend on the saved placement or an increase past that limit. */
static bool test_resize_step(cui_app *app,HWND hwnd,int width,int height,
    const char *phase,RECT *actual){
    RECT before={0},after={0};
    if(!GetClientRect(hwnd,&before))return false;
    BOOL resized=SetWindowPos(hwnd,NULL,0,0,width,height,
        SWP_NOMOVE|SWP_NOZORDER|SWP_NOACTIVATE);
    BOOL read=GetClientRect(hwnd,&after);
    const cui_draw_data *dd=cui_get_draw_data(cui_app_ui(app));
    bool ok=resized&&read&&(after.right!=before.right||after.bottom!=before.bottom)&&
        dd->width_px==after.right&&dd->height_px==after.bottom;
    fprintf(stderr,"live resize %s: requested outer=%dx%d before=%ldx%ld after=%ldx%ld draw=%dx%d SetWindowPos=%d read=%d result=%s\n",
        phase,width,height,before.right,before.bottom,after.right,after.bottom,
        dd->width_px,dd->height_px,(int)resized,(int)read,ok?"PASS":"FAIL");
    if(actual)*actual=after;
    return ok;
}
static int test_live_resize(cui_app *app){
    HWND hwnd=(HWND)cui_app_native_window(app);
    RECT outer,client;
    if(!GetWindowRect(hwnd,&outer)||!GetClientRect(hwnd,&client))return 0;
    const int original_width=outer.right-outer.left,original_height=outer.bottom-outer.top;
    /* Pick an area below the initial window size and above all four
       minimum sizes (logical pixels). Convert using the window DPI. */
    UINT dpi=GetDpiForWindow(hwnd);
    if(!dpi)dpi=96;
    int width=MulDiv(640,(int)dpi,96)+(original_width-client.right);
    int height=MulDiv(440,(int)dpi,96)+(original_height-client.bottom);
    if(!SetWindowPos(hwnd,NULL,0,0,width,height,SWP_NOMOVE|SWP_NOZORDER|SWP_NOACTIVATE))return 0;
    if(!GetWindowRect(hwnd,&outer)||!GetClientRect(hwnd,&client))return 0;
    width=outer.right-outer.left;height=outer.bottom-outer.top;
    SendMessageW(hwnd,WM_ENTERSIZEMOVE,0,0);
    RECT grown={0},restored={0};
    bool grow_ok=test_resize_step(app,hwnd,width+32,height+24,"grow",&grown);
    bool shrink_ok=test_resize_step(app,hwnd,width,height,"shrink",&restored);
    bool ok=grow_ok&&shrink_ok&&grown.right>=client.right&&grown.bottom>=client.bottom&&
        restored.right==client.right&&restored.bottom==client.bottom;
    SendMessageW(hwnd,WM_EXITSIZEMOVE,0,0);
    SetWindowPos(hwnd,NULL,0,0,original_width,original_height,SWP_NOMOVE|SWP_NOZORDER|SWP_NOACTIVATE);
    return ok;
}

int orca_cui_self_test(void) {
    cui_app_desc desc = description();
    desc.hidden = true;
    cui_app *app = cui_app_create(&desc);
    if (!app) return 10;
    char title[128];
    if (!GetWindowTextA((HWND)cui_app_native_window(app), title, sizeof(title)) ||
        strcmp(title, "dotOrcA v" DOTORCA_VERSION)) {
        cui_app_destroy(app);
        return 18;
    }
    int result = 15;
    if (!apply_window_icon((HWND)cui_app_native_window(app))) {
        cui_app_destroy(app);
        return result;
    }
    result = 11;
    window_state window = { .mib = "100", .percent = "50", .codec = 1, .font_pending = 1, .font_tried = 1, .icon_tried = 1 };
    window.main_app=app;
    cui_app_set_live_frame(app,frame,&window);
    if (!cui_app_is_software(app) || !cui_app_frame(app)) goto done;
    cui_ctx *ui = cui_app_ui(app);
    frame(ui, &window);
    cui_end_frame(ui);
    result=28;
    if(!test_live_resize(app))goto done;
    result=11;
    if (!post_test_drop((HWND)cui_app_native_window(app)) || !cui_app_frame(app)) goto done;
    frame(ui, &window);
    cui_end_frame(ui);
    char status[768];
    uint32_t count = 0;
    orca_job_row a, b;
    result = 12;
    if (orca_frame(status, sizeof(status), &count) < 0 || count != 2 ||
        orca_row(0, &a, sizeof(a)) != 1 || orca_row(1, &b, sizeof(b)) != 1 ||
        strcmp(a.name, "小K 的鹅腿坟场 & (黑洞) ^ % !.avi") ||
        strcmp(b.name, "-movie 🎬.mp4")) goto done;
    result = 17;
    if (!open_detail(&window,a.id)) goto done;
    tick_detail(&window);
    if (!window.detail || !cui_app_is_software(window.detail->app)) goto done;
    result=29;
    if(!test_live_resize(window.detail->app))goto done;
    close_detail(&window);
    result = 13;
    if (orca_action(CANCEL, b.id) != 1 || orca_frame(status, sizeof(status), &count) < 0 ||
        !strstr(status, "1 cancelled") || orca_row(1,&b,sizeof(b)) != 1 || !(b.flags & 4u)) goto done;
    orca_queue_summary test_summary={0};char test_notice[768]={0};
    if(orca_summary(&test_summary,sizeof(test_summary),test_notice,sizeof(test_notice))!=1||test_summary.total!=2||test_summary.cancelled!=1||test_summary.finished!=1||orca_row_matches(0,5)!=0||orca_row_matches(1,5)!=1||orca_row_matches(0,0)!=1)goto done;
    {
        orca_queue_summary sample={0};char space[128]={0};
        sample.archive_same_name=1;
        sample.released_bytes=UINT64_C(12884901888);
        sample.pending_bytes=UINT64_C(1610612736);
        if(!archive_space_label(2,&sample,space,sizeof(space))||
            !strstr(space,"12.00 + 1.50 GiB")||
            archive_space_label(0,&sample,space,sizeof(space))||
            archive_space_label(1,&sample,space,sizeof(space)))goto done;
        sample.archive_same_name=0;
        if(archive_space_label(2,&sample,space,sizeof(space)))goto done;
        sample.normal_same_name=1;sample.normal_released_bytes=UINT64_C(2147483648);
        if(!archive_space_label(0,&sample,space,sizeof(space))||!strstr(space,"2.00 + 0.00 GiB")||
           !archive_space_label(1,&sample,space,sizeof(space))||archive_space_label(2,&sample,space,sizeof(space)))goto done;
    }
    window.result_filter=5;
    if(!cui_app_frame(app))goto done;
    frame(ui,&window);
    if(window.result_filter!=5)goto done;
    window.result_filter=0;
    if (orca_action(CLEAR_FINISHED, 0) != 1 || orca_frame(status, sizeof(status), &count) < 0 ||
        count != 1) goto done;
    result = 16;
    /* Render the modal in the normal frame path; opening/dismissing it
       must not clear the queue. The positive action is covered below. */
    window.confirm_clear_all = true;
    if (!cui_app_frame(app)) goto done;
    frame(ui, &window);
    if (orca_frame(status, sizeof(status), &count) < 0 || count != 1) goto done;
    window.confirm_clear_all = false;
    if (!cui_app_frame(app)) goto done;
    frame(ui, &window);
    if (orca_frame(status, sizeof(status), &count) < 0 || count != 1) goto done;
    result = 14;
    if (orca_action(CLEAR_ALL, 0) != 1 || orca_frame(status, sizeof(status), &count) < 0 ||
        count != 0) goto done;
    /* Real argv cold import and real cross-process warm import. CI supplies
       the two cold paths; a manual --self-test without paths still tests IPC. */
    result = 20;
    if (shell_start(2) != 1) goto done;
    install_advanced(&window);
    HWND shell_hwnd = (HWND)cui_app_native_window(app);
    if (!window.old_proc || !shell_mark(shell_hwnd)) goto done;
    int cold_count = shell_pending_units ? 2 : 0;
    shell_drain(&window);
    if (orca_frame(status, sizeof(status), &count) < 0 || count != (uint32_t)cold_count) goto done;
    if (cold_count && (orca_row(0, &a, sizeof(a)) != 1 || orca_row(1, &b, sizeof(b)) != 1 ||
        strcmp(a.name, "启动 小K & (黑洞) ^ % !.avi") || strcmp(b.name, "-cold 🎬.mp4"))) goto done;
    result = 21;
    if (!shell_test_child(shell_hwnd)) goto done;
    shell_drain(&window);
    if (orca_frame(status, sizeof(status), &count) < 0 || count != (uint32_t)cold_count+2 ||
        orca_row((uint32_t)cold_count, &a, sizeof(a)) != 1 ||
        orca_row((uint32_t)cold_count+1, &b, sizeof(b)) != 1 ||
        strcmp(a.name, "转发 鹅腿 & (黑洞) ^ % !.avi") || strcmp(b.name, "-forward 🎬.mp4") ||
        !(a.flags & 1u) || !(b.flags & 1u)) goto done;
    result = 22;
    /* Invalid IPC is not accepted or partially queued. */
    { const wchar_t bad[] = { L'a', 0 };
      COPYDATASTRUCT copy = { SHELL_COPY_TAG, sizeof(bad), (void *)bad };
      if (shell_receive(&copy) || shell_pending_units) goto done; }
    /* Exercise the native menu command and UTF-16 conversion with a synthetic
       clipboard payload; do not overwrite the user's real clipboard. */
    result = 23;
    /* Validate row and blank-area native menu contracts without opening a
       popup or launching a user's associated application in CI. */
    {
        HMENU source=context_menu(1,CONTEXT_SOURCE), output=context_menu(1,CONTEXT_OUTPUT),
            both=context_menu(1,CONTEXT_SOURCE|CONTEXT_OUTPUT), missing=context_menu(1,0), blank=context_menu(0,0);
        bool menus_ok=source&&output&&both&&missing&&blank&&GetMenuItemCount(source)==2&&
            GetMenuItemCount(output)==2&&GetMenuItemCount(both)==5&&GetMenuItemCount(missing)==2&&GetMenuItemCount(blank)==1&&
            GetMenuItemID(source,0)==MENU_OPEN_FILE&&GetMenuItemID(source,1)==MENU_OPEN_DIR&&
            GetMenuItemID(output,0)==MENU_OPEN_OUTPUT&&GetMenuItemID(output,1)==MENU_OPEN_OUTPUT_DIR&&
            GetMenuItemID(both,0)==MENU_OPEN_FILE&&GetMenuItemID(both,1)==MENU_OPEN_OUTPUT&&
            GetMenuItemID(both,3)==MENU_OPEN_DIR&&GetMenuItemID(both,4)==MENU_OPEN_OUTPUT_DIR&&
            (GetMenuState(missing,MENU_OPEN_FILE,MF_BYCOMMAND)&MF_GRAYED)!=0&&
            (GetMenuState(missing,MENU_OPEN_DIR,MF_BYCOMMAND)&MF_GRAYED)!=0&&GetMenuItemID(blank,0)==MENU_IMPORT;
        if(source)DestroyMenu(source);if(output)DestroyMenu(output);if(both)DestroyMenu(both);
        if(missing)DestroyMenu(missing);if(blank)DestroyMenu(blank);
        if(!menus_ok ||
            context_file_command(MENU_OPEN_DIR)!=MENU_OPEN_FILE ||
            context_file_command(MENU_OPEN_OUTPUT_DIR)!=MENU_OPEN_OUTPUT ||
            context_file_command(MENU_OPEN_FILE)!=MENU_OPEN_FILE ||
            context_file_command(MENU_OPEN_OUTPUT)!=MENU_OPEN_OUTPUT)goto done;
    }
    if (GetMenuState(GetSystemMenu(shell_hwnd,FALSE),ORCA_CLIPBOARD,MF_BYCOMMAND)==(UINT)-1) goto done;
    SendMessageW(shell_hwnd, WM_SYSCOMMAND, ORCA_CLIPBOARD, 0);
    if (!window.clipboard_pending) goto done;
    window.clipboard_pending=false;
    {
        static const wchar_t clip[] =
            L"\"C:\\Test & ( ) ^ % !\\剪贴板 鹅腿.avi\"\r\n"
            L"C:\\Test\\-clip \xD83C" L"\xDFAC.mp4\n\nrelative.mp4";
        if (clipboard_submit(clip, sizeof(clip)/sizeof(clip[0])-1) != 1 ||
            orca_frame(status,sizeof(status),&count)<0 || count!=(uint32_t)cold_count+4 ||
            orca_row((uint32_t)cold_count+2,&a,sizeof(a))!=1 ||
            orca_row((uint32_t)cold_count+3,&b,sizeof(b))!=1 ||
            strcmp(a.name,"剪贴板 鹅腿.avi") || strcmp(b.name,"-clip 🎬.mp4") ||
            !(a.flags & 1u) || !(b.flags & 1u) ||
            !strstr(status,"Clipboard: 2 added, 1 invalid, 0 rejected")) goto done;
    }
    result = 24;
    /* Real menu, separate HWND; repeat open retains draft, closing discards it. */
    SendMessageW(shell_hwnd,WM_SYSCOMMAND,ORCA_ADVANCED,0);
    if(!window.advanced_pending||window.advanced_app)goto done;
    tick_advanced(&window);
    if(!window.advanced_app||!cui_app_is_software(window.advanced_app))goto done;
    HWND settings_hwnd=(HWND)cui_app_native_window(window.advanced_app);
    if(!settings_hwnd||settings_hwnd==shell_hwnd||(GetWindowLongPtrW(settings_hwnd,GWL_STYLE)&WS_CHILD))goto done;
    result=30;
    if(!test_live_resize(window.advanced_app))goto done;
    result=24;
    window.archive_mode=2;
    window.archive_same_name=1;
    int committed_parallel=orca_get_parallel_jobs();
    int committed_output_mode=orca_get_output_mode();
    int committed_normal_same_name=orca_get_normal_same_name();
    window.normal_same_name=!committed_normal_same_name;
    window.output_mode=(committed_output_mode+1)%3;
    window.parallel_index=committed_parallel==1?1:0;
    SendMessageW(shell_hwnd,WM_SYSCOMMAND,ORCA_ADVANCED,0);
    tick_advanced(&window);
    if(!window.advanced_app||cui_app_native_window(window.advanced_app)!=settings_hwnd||window.archive_mode!=2||window.archive_same_name!=1||window.parallel_index!=(committed_parallel==1?1:0)||window.output_mode!=(committed_output_mode+1)%3||window.normal_same_name==committed_normal_same_name)goto done;
    int32_t committed_mode=0,committed_same=0;
    if(orca_get_archive(&committed_mode,&committed_same)!=1)goto done;
    close_advanced(&window);
    if(!open_advanced(&window)||window.archive_mode!=committed_mode||window.archive_same_name!=committed_same||window.parallel_index!=committed_parallel-1||window.output_mode!=committed_output_mode||window.normal_same_name!=committed_normal_same_name)goto done;
    tick_advanced(&window);
    close_advanced(&window);
    result = 27;
    SendMessageW(shell_hwnd,WM_SYSCOMMAND,ORCA_NVENC,0);
    if(!window.nvenc_pending||window.nvenc_app)goto done;
    tick_nvenc(&window);
    if(!window.nvenc_app||!cui_app_is_software(window.nvenc_app))goto done;
    HWND nvenc_hwnd=(HWND)cui_app_native_window(window.nvenc_app);
    if(!nvenc_hwnd||nvenc_hwnd==shell_hwnd||(GetWindowLongPtrW(nvenc_hwnd,GWL_STYLE)&WS_CHILD))goto done;
    result=31;
    if(!test_live_resize(window.nvenc_app))goto done;
    result=27;
    window.nvenc[0].multipass=2;window.nvenc[1].spatial_aq=15;
    SendMessageW(shell_hwnd,WM_SYSCOMMAND,ORCA_NVENC,0);
    tick_nvenc(&window);
    if(!window.nvenc_app||cui_app_native_window(window.nvenc_app)!=nvenc_hwnd||window.nvenc[0].multipass!=2||window.nvenc[1].spatial_aq!=15)goto done;
    if(!nvenc_draft(&window,0,1)||window.nvenc[0].multipass!=0||window.nvenc[1].spatial_aq!=15)goto done;
    orca_nvenc committed[3],draft[3];
    for(int i=0;i<3;i++)if(orca_get_nvenc(i,&committed[i],0)!=1)goto done;
    strcpy(window.nvenc_limit[2],"0");
    if(nvenc_collect(&window,draft))goto done;
    strcpy(window.nvenc_limit[2],"25");
    if(!nvenc_collect(&window,draft)||draft[2].limit_mbps!=25)goto done;
    close_nvenc(&window);
    if(!open_nvenc(&window)||memcmp(window.nvenc,committed,sizeof(committed)))goto done;
    tick_nvenc(&window);close_nvenc(&window);
    result = 25;
    // Native timer dispatch while only unstarted tasks exist must disarm
    // without showing a phantom bar or changing queue state.
    taskbar_arm(&window);
    if(!window.taskbar_timer)goto done;
    SendMessageW(shell_hwnd,WM_TIMER,ORCA_TASKBAR_TIMER,0);
    if(window.taskbar_timer||window.taskbar_last>=0||orca_taskbar_progress()!=-1)goto done;
    result = 26;
    // Exercise the actual COM interface acquisition. The hidden CI window
    // cannot attest to the appearance of an Explorer taskbar button.
    {
        HRESULT init=CoInitializeEx(NULL,COINIT_APARTMENTTHREADED);
        if(FAILED(init)&&init!=RPC_E_CHANGED_MODE)goto done;
        ITaskbarList3 *probe=NULL;
        HRESULT hr=taskbar_create(&probe);
        bool acquired=SUCCEEDED(hr)&&probe!=NULL;
        if(probe)ITaskbarList3_Release(probe);
        if(SUCCEEDED(init))CoUninitialize();
        if(!acquired)goto done;
    }
    result = 0;
done:
    if (window.old_proc) {
        HWND hwnd = (HWND)cui_app_native_window(app);
        RemovePropW(hwnd, shell_property);
        SetWindowLongPtrW(hwnd, GWLP_WNDPROC, (LONG_PTR)window.old_proc);
        RemovePropW(hwnd, L"dotOrcA.window");
    }
    close_nvenc(&window);
    close_advanced(&window);
    close_detail(&window);
    taskbar_close(&window);
    cui_app_set_live_frame(app,NULL,NULL);
    cui_app_destroy(app);
    return result;
}
