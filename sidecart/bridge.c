#include "diagnostics.h"
#include "bridge.h"
#include "input_history.h"
#include <string.h>

static char current[ISO_REQUEST_SIZE];
static unsigned current_size;
static uint32_t received;
static int waiting;
static struct input_history inputs;

/* Keep a completed but uncollected Studio answer across a handoff. Unlike
   a state query, a command such as a trim must never take over the slot. */
static struct {
    char request[ISO_REQUEST_SIZE], reply[ISO_REPLY_CAP];
    unsigned request_size, reply_size;
    uint32_t at;
} held;

void iso_bridge_guest_reset(void) {
    /* Nothing committed by the old process is live in the new session.
       Retire even the last state query so its caller cannot see stale data. */
    if (held.reply_size && !input_retired(&inputs,held.request+ISO_ID_POS))
        retire_input(&inputs,held.request+ISO_ID_POS);
    if (current_size) retire_input(&inputs,current+ISO_ID_POS);
    current_size=held.reply_size=0;
    waiting=0;
}

int iso_bridge_pending(uint32_t now) {
    /* A session overwrite can spend several seconds rotating its floppy backup. */
    int op=current[ISO_OP_POS];
    unsigned limit=(op=='S' || op=='T' || op=='A' || op=='I')?5000u:30000u;
    return waiting && (uint32_t)(now-received)<limit;
}

static int error_reply(const char *request,const char *message,char *reply) {
    unsigned prefix=ISO_ID_POS+ISO_ID_LEN;
    memcpy(reply,request,prefix);
    strcpy(reply+prefix,"\",\"result\":\"");
    strcat(reply,message);
    strcat(reply,"\"}\n");
    return (int)strlen(reply);
}

/* The Atari closes its reply before the cartridge reads it. A locked,
   incomplete or previous file cannot release a pending request. */
static int read_answer(char *reply) {
    int size=iso_read_reply(reply,ISO_REPLY_CAP);
    if (size<=0) return size;
    unsigned prefix=ISO_ID_POS+ISO_ID_LEN;
    const char field[]="\",\"result\":\"";
    if ((unsigned)size<=prefix+sizeof(field)+2 || size>ISO_REPLY_CAP ||
        reply[size-2]!='}' || reply[size-1]!='\n' ||
        !iso_equal(reply,current,prefix) || !iso_equal(reply+prefix,field,sizeof(field)-1))
        return 0;
    return size;
}

int iso_bridge_line(const char *line,unsigned n,uint32_t now,char reply[ISO_REPLY_CAP]) {
    int args[4];
    int op=iso_request(line,n,args);
    if (!op) return 0;
    if (op=='B') {
        /* Each block is pinned to the ID of a completed screen capture. */
        if (!current_size || current[ISO_OP_POS]!='G' || waiting ||
            !iso_equal(current+ISO_ID_POS,line+ISO_ID_POS,ISO_ID_LEN))
            return error_reply(line,"stale-frame",reply);
        unsigned char block[ISO_FRAME_CHUNK];
        if (!iso_read_frame(line+ISO_ID_POS,args[0],block))
            return error_reply(line,"frame-read-error",reply);
        int len=error_reply(line,"ok",reply)-2;
        char *p=reply+len;
        const char field[]=",\"block\":";
        memcpy(p,field,sizeof(field)-1);p+=sizeof(field)-1;
        unsigned index=args[0];
        if(index>=100) *p++='0'+index/100;
        if(index>=10) *p++='0'+index/10%10;
        *p++='0'+index%10;
        const char data[]=",\"hex\":\"";
        memcpy(p,data,sizeof(data)-1);p+=sizeof(data)-1;
        const char hex[]="0123456789abcdef";
        for(unsigned i=0;i<sizeof block;i++) {
            *p++=hex[block[i]>>4];*p++=hex[block[i]&15];
        }
        memcpy(p,"\"}\n",3);
        return (int)(p-reply)+3;
    }
    if (held.reply_size && iso_equal(held.request+ISO_ID_POS,line+ISO_ID_POS,ISO_ID_LEN)) {
        if (n!=held.request_size || !iso_equal(line,held.request,n))
            return error_reply(line,"id-conflict",reply);
        memcpy(reply,held.reply,held.reply_size);
        return (int)held.reply_size;
    }
    int same=n==current_size && iso_equal(line,current,n);
    if (!same) {
        if (current_size && iso_equal(current+ISO_ID_POS,line+ISO_ID_POS,ISO_ID_LEN))
            return error_reply(line,"id-conflict",reply);
        if (input_retired(&inputs,line+ISO_ID_POS))
            return error_reply(line,"retired",reply);
        int completed=0;
        if (iso_bridge_pending(now)) {
            if ((op!='S' && op!='I') || (held.reply_size && now-held.at<31000u))
                return error_reply(line,"in-use",reply);
            completed=read_answer(reply);
            if (completed<0) return error_reply(line,"read-error",reply);
            if (!completed) return error_reply(line,"in-use",reply);
        }
        int stored=iso_write_request(line,n);
        diag_store(MAIL_STUDIO, line+ISO_ID_POS, stored);
        if (stored<0) return 0;
        if (!stored) return error_reply(line,"write-error",reply);
        if (current_size && current[ISO_OP_POS]!='S' && current[ISO_OP_POS]!='I' &&
            current[ISO_OP_POS]!='G') retire_input(&inputs,current+ISO_ID_POS);
        if (completed) {
            memcpy(held.request,current,current_size);
            memcpy(held.reply,reply,(unsigned)completed);
            held.request_size=current_size;
            held.reply_size=(unsigned)completed;
            held.at=now;
        }
        memcpy(current,line,n);
        current_size=n;
        received=now;
        waiting=1;
    }
    int size=read_answer(reply);
    if (size<0) return error_reply(line,"read-error",reply);
    if (!size) {
        if (waiting && !iso_bridge_pending(now)) return error_reply(line,"expired",reply);
        return 0;
    }
    waiting=0;
    return size;
}
