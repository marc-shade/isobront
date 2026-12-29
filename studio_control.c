#include "studio.h"
#include "sidecart/wire.h"

/* Firmware from before the name Isobront writes VSCTRL\READY.VS1 at every
   start. Newer firmware removes that mark. While it is there, the old firmware
   ran last, so it is looked for first. */
#define FOLDER(name) ISO_CONTROL_DRIVE ":\\" name "\\"
static const struct mailbox { const char *ready,*mark,*request,*reply,*frame; } mailboxes[]={
    {FOLDER("VSCTRL") "READY.VS1","VS1\n",FOLDER("VSCTRL") "REQUEST.JSN",
     FOLDER("VSCTRL") "REPLY.JSN",FOLDER("VSCTRL") ISO_FRAME_FILE},
    {FOLDER("ISOCTRL") "READY.IB1","IB1\n",FOLDER("ISOCTRL") "REQUEST.JSN",
     FOLDER("ISOCTRL") "REPLY.JSN",FOLDER("ISOCTRL") ISO_FRAME_FILE}};

static char last_id[ISO_ID_LEN];
static _Alignas(2) char reply[ISO_REPLY_CAP];
static long reply_size;
static const struct mailbox *mailbox; /* The one with a mark at launch. */
static Tick next_poll;

/* No filesystem polling unless the operator selected the control build and
   its mailbox was present at launch. Never dispatch a pre-launch request. */
static long read_request(char *buf) {
    long h=gd_fopen(mailbox->request,0);
    if (h<0) return h;
    long n=gd_fread(h,ISO_REQUEST_SIZE+1,buf);
    if (gd_fclose(h)<0) return -1;
    return n;
}

void studio_control_open(void) {
    _Alignas(2) char buf[ISO_REQUEST_SIZE+1];
    for (unsigned i=0; !mailbox && i<2; i++) {
        long h=gd_fopen(mailboxes[i].ready,0);
        if (h<0) continue;
        long n=gd_fread(h,5,buf);
        if (gd_fclose(h)==0 && n==4 && iso_equal(buf,mailboxes[i].mark,4)) mailbox=&mailboxes[i];
    }
    if (!mailbox) return;
    long n=read_request(buf);
    int args[4];
    if (n>=0 && iso_request(buf,n,args))
        for (unsigned i=0; i<ISO_ID_LEN; i++) last_id[i]=buf[ISO_ID_POS+i];
}

static void publish(void) {
    long h=gd_fcreate(mailbox->reply,0);
    if (h<0) return;
    long n=gd_fwrite(h,reply_size,reply);
    if (gd_fclose(h)==0 && n==reply_size) reply_size=0;
}

static char *add(char *p,const char *s) {
    while (*s) *p++=*s++;
    return p;
}

static char *number_field(char *p,const char *key,int value) {
    p=add(p,key);
    if (value>=10) *p++='0'+value/10;
    *p++='0'+value%10;
    return p;
}

static int write_frame(const char *id) {
    long f=gd_fcreate(mailbox->frame,0);
    if(f<0) return 0;
    /* A GEMDOS transfer may require a word-aligned buffer. */
    _Alignas(2) char header[ISO_ID_LEN];
    for(unsigned i=0;i<ISO_ID_LEN;i++) header[i]=id[i];
    int ok=gd_fwrite(f,sizeof header,header)==sizeof header;
    const Byte *frame=(const Byte *)studio_frame();
    for(unsigned pos=0;ok && pos<ISO_FRAME_BYTES;pos+=2000) {
        ok=gd_fwrite(f,2000,frame+pos)==2000;
        buffer_midi_input();
    }
    return gd_fclose(f)==0 && ok;
}
static char *add_notice(char *p) {
    p=add(p,",\"notice\":\"");
    for(const char *s=notice;s && *s && p<reply+ISO_REPLY_CAP-5;s++) {
        if(*s=='"' || *s=='\\') *p++='\\';
        *p++=(unsigned char)*s>=32 && (unsigned char)*s<127?*s:'?';
    }
    *p++='"';
    return p;
}
void studio_control_poll(Tick now,int pressed) {
    if (!mailbox || (long)(now-next_poll)<0) return;
    next_poll=now+50; /* 200 Hz TOS clock */
    if (reply_size) {publish();return;}
    _Alignas(2) char buf[ISO_REQUEST_SIZE+1];
    long n=read_request(buf);
    int args[4]={0};
    int op=n>=0 ? iso_request(buf,n,args) : 0;
    if (!op || op=='B' || iso_equal(last_id,buf+ISO_ID_POS,ISO_ID_LEN)) return;
    StudioControlState state;
    int accepted=studio_control_action(op,args,pressed,&state,now);
    int frame_error=op=='G' && !write_frame(buf+ISO_ID_POS);
    char *p=add(reply,ISO_PREFIX);
    for (unsigned i=0;i<ISO_ID_LEN;i++) *p++=last_id[i]=buf[ISO_ID_POS+i];
    p=add(p,frame_error?"\",\"result\":\"frame-write-error\"":accepted?"\",\"result\":\"ok\"":"\",\"result\":\"busy\"");
    p=number_field(p,",\"page\":",state.page);
    p=number_field(p,",\"desk\":",state.desk);
    p=number_field(p,",\"strip\":",state.strip);
    p=number_field(p,",\"bank\":",state.bank);
    p=number_field(p,",\"track\":",state.track);
    if(op!='S' && op!='T' && op!='A') {
        p=number_field(p,",\"pending\":",state.pending);
        p=number_field(p,",\"playing\":",state.playing);
        p=number_field(p,",\"recording_requested\":",state.recording_requested);
        p=number_field(p,",\"audio_waiting\":",state.audio_waiting);
        p=add_notice(p);
    }
    p=add(p,"}\n");
    reply_size=p-reply;
    publish();
}
