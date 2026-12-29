/* Drives Emulator runtime adapter. Called from its single emulation loop. */
#include "wifi_dispatch.h"
#include "pico_control.h"
#ifdef ISO_RUNTIME_WATCHDOG
#include "runtime_health.h"
#endif
#ifdef ISO_CONTROL_WIFI
#include "wifi_control.h"
#endif
#include "ff.h"
#include "pico/stdlib.h"
#include "tusb.h"
#include <stdio.h>
#include <string.h>
#include <strings.h>

static char request_path[144], reply_path[144], frame_path[144];
static char gem_paths[4][144];
static bool gem_ready;
static bool ready, runtime, usb_ok;
static char line[GEM_LINE_CAP], reply[GEM_OUTPUT_CAP];
static unsigned used, sent, output;

static uint32_t now_ms(void) {return to_ms_since_boot(get_absolute_time());}

static int store(const char *path,const char *record,unsigned n) {
    FIL f;
    FRESULT r=f_open(&f,path,FA_WRITE|FA_CREATE_ALWAYS);
    if (r==FR_LOCKED) return -1;
    if (r!=FR_OK) return 0;
    UINT written=0;
    r=f_write(&f,record,n,&written);
    return f_close(&f)==FR_OK && r==FR_OK && written==n;
}

/* A Studio program looks for the mark of the old firmware first and then uses
   the old folder. This firmware does not serve that folder, so its mark goes.
   The folder and its other files belong to the user. */
static void remove_old_mark(const char *root) {
    char mark[144];
    int len=snprintf(mark,sizeof mark,"%s%sVSCTRL/READY.VS1",root,
                     *root && root[strlen(root)-1]=='/' ? "" : "/");
    if (len<0 || len>=(int)sizeof mark) return;
    if (f_unlink(mark)==FR_DENIED && f_chmod(mark,0,AM_RDO)==FR_OK) f_unlink(mark);
}

bool iso_control_prepare(const char *root) {
    char dir[120], marker[144];
    remove_old_mark(root);
    int len=snprintf(dir,sizeof dir,"%s%sISOCTRL",root,
                     *root && root[strlen(root)-1]=='/' ? "" : "/");
    if (len<0 || len>=(int)sizeof dir) return false;
    FRESULT r=f_mkdir(dir);
    if (r!=FR_OK && r!=FR_EXIST) return false;
    snprintf(marker,sizeof marker,"%s/READY.IB1",dir);
    snprintf(request_path,sizeof request_path,"%s/REQUEST.JSN",dir);
    snprintf(reply_path,sizeof reply_path,"%s/REPLY.JSN",dir);
    snprintf(frame_path,sizeof frame_path,"%s/" ISO_FRAME_FILE,dir);
    ready=store(marker,"IB1\n",4)==1;
    len=snprintf(dir,sizeof dir,"%s%sREMOTE",root,
                 *root && root[strlen(root)-1]=='/' ? "" : "/");
    if (len>=0 && len<(int)sizeof dir) {
        r=f_mkdir(dir);
        gem_ready=(r==FR_OK || r==FR_EXIST);
        const char *const names[]={"ACK.TXT","SCREEN.PI","KEYTBL.BIN","CMD.TXT"};
        for (unsigned i=0;i<4;i++) snprintf(gem_paths[i],sizeof gem_paths[i],"%s/%s",dir,names[i]);
    }
#ifdef ISO_CONTROL_WIFI
    if (ready && gem_ready) wifi_control_prepare(root);
#endif
    return ready;
}
int gem_store(const char *record,unsigned n) {
    return gem_ready ? store(gem_paths[3],record,n) : 0;
}
int gem_read(enum gem_file file,unsigned total,unsigned offset,char *data,unsigned n) {
    FIL f;
    if (!gem_ready) return -1;
    FRESULT r=f_open(&f,gem_paths[file],FA_READ);
    if (r==FR_NO_FILE || r==FR_LOCKED) return 0;
    if (r!=FR_OK) return -1;
    UINT count=0;
    int ok=(!total || f_size(&f)==total) && f_lseek(&f,offset)==FR_OK &&
           f_read(&f,data,n,&count)==FR_OK;
    return f_close(&f)==FR_OK && ok ? (int)count : -1;
}
int iso_write_request(const char *record,unsigned n) {
    return ready ? store(request_path,record,n) : 0;
}
int iso_read_reply(char *record,unsigned capacity) {
    FIL f;
    FRESULT r=f_open(&f,reply_path,FA_READ);
    if (r==FR_NO_FILE || r==FR_LOCKED) return 0;
    if (r!=FR_OK) return -1;
    UINT size=0;
    r=f_read(&f,record,capacity,&size);
    return f_close(&f)==FR_OK && r==FR_OK ? (int)size : -1;
}
int iso_read_frame(const char *id,unsigned block,unsigned char data[ISO_FRAME_CHUNK]) {
    FIL f;
    if (!ready || f_open(&f,frame_path,FA_READ)!=FR_OK) return 0;
    char header[ISO_ID_LEN];
    UINT size;
    int ok=f_size(&f)==ISO_ID_LEN+ISO_FRAME_BYTES &&
        f_read(&f,header,sizeof header,&size)==FR_OK && size==sizeof header &&
        iso_equal(header,id,ISO_ID_LEN) && f_lseek(&f,ISO_ID_LEN+block*ISO_FRAME_CHUNK)==FR_OK &&
        f_read(&f,data,ISO_FRAME_CHUNK,&size)==FR_OK && size==ISO_FRAME_CHUNK;
    return f_close(&f)==FR_OK && ok;
}
void iso_control_drive_call(uint16_t command) {
#ifdef ISO_RUNTIME_WATCHDOG
    runtime_health_command(command);
#endif
    diag_drive_call(command, now_ms());
}
void iso_control_guest_reset(void) {
    /* GEMDRIVE's guest reset does not restart the Pico or its transports.
       Make both old inboxes invisible without touching the SD card. */
    gem_guest_reset();
    iso_bridge_guest_reset();
}
bool iso_control_idle_path(const char *path) {
    enum mailbox box;
    if (gem_ready && !strcasecmp(path,gem_paths[3])) box = MAIL_GEM;
    else if (ready && !strcasecmp(path,request_path)) box = MAIL_STUDIO;
    else return false;
    uint32_t now = now_ms();
    int pending = box == MAIL_GEM ? gem_pending(now) : iso_bridge_pending(now);
#ifdef ISO_RUNTIME_WATCHDOG
    runtime_health_guest_seen(now);
#endif
    diag_open(box, now, pending);
    return !pending;
}
bool iso_control_runtime(void) {return runtime;}

void iso_control_start(void) {
    if (!ready) return;
    if (tud_inited()) {
        tud_disconnect();
        tud_deinit(BOARD_TUD_RHPORT);
        sleep_ms(30); /* Let the host retire the setup-mode MSC device. */
    }
    runtime=true;
#ifdef ISO_RUNTIME_WATCHDOG
    runtime_health_start(now_ms());
#endif
    usb_ok=tud_init(BOARD_TUD_RHPORT);
    if (usb_ok) tud_connect();
}

void iso_control_tick(void) {
#ifdef ISO_RUNTIME_WATCHDOG
    runtime_health_tick(now_ms());
#endif
#ifdef ISO_CONTROL_WIFI
    wifi_control_tick(now_ms());
#endif
    if (!usb_ok) return;
    tud_task_ext(0,false);
    if (!tud_cdc_connected()) {used=sent=output=0;return;}
    if (sent<output) {
        sent+=tud_cdc_write(reply+sent,output-sent);
        tud_cdc_write_flush();
        return;
    }
    /* Bound the work per cartridge loop even when the host floods the port. */
    for (unsigned i=0;i<64 && tud_cdc_available();i++) {
        int c=tud_cdc_read_char();
        if (c<0) break;
        if (used<sizeof line) line[used++]=(char)c;
        else used=sizeof line+1;
        if (c=='\n') {
#ifdef ISO_WIFI_SIGNAL
            if (used >= 3 && line[2] == 's')
                output=wifi_signal_request(line,used,now_ms(),reply);
            else
#endif
            output=iso_control_dispatch(line,used,now_ms(),reply);
            used=sent=0;
            break;
        }
    }
}
