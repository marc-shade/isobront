#ifndef ISO_CONTROL_WIRE_H
#define ISO_CONTROL_WIRE_H

/* A newline commits one canonical JSON request. Both processors validate it. */
#define ISO_PREFIX "{\"v\":1,\"id\":\""
#define ISO_ID_LEN 16
#define ISO_OP_FIELD "\",\"op\":\""
#define ISO_ID_POS (sizeof(ISO_PREFIX)-1)
#define ISO_OP_POS (ISO_ID_POS + ISO_ID_LEN + sizeof(ISO_OP_FIELD)-1)
#define ISO_REQUEST_SIZE 80
#define ISO_REPLY_CAP 400
#define ISO_FRAME_CHUNK 128
#define ISO_FRAME_BYTES 32000
#define ISO_FRAME_FILE "FRAME.BIN"

static inline int iso_equal(const char *a, const char *b, unsigned count) {
    while (count--) if (*a++ != *b++) return 0;
    return 1;
}

static inline int iso_request(const char *s, unsigned n, int args[4]) {
    if (n < ISO_OP_POS+4 || n > ISO_REQUEST_SIZE ||
        !iso_equal(s, ISO_PREFIX, ISO_ID_POS) ||
        !iso_equal(s+ISO_ID_POS+ISO_ID_LEN, ISO_OP_FIELD, sizeof(ISO_OP_FIELD)-1)) return 0;
    for (unsigned i=0; i<ISO_ID_LEN; i++) {
        char c=s[ISO_ID_POS+i];
        if ((c<'0' || c>'9') && (c<'a' || c>'f')) return 0;
    }
    int op=s[ISO_OP_POS];
    unsigned count;
    switch(op) {
    case 'S':case 'T':case 'A':case 'I':case 'G':count=0;break;
    case 'F':case 'K':case 'J':case 'B':count=1;break;
    case 'H':case 'M':case 'U':case 'C':count=2;break;
    case 'D':count=4;break;
    default:return 0;
    }
    unsigned at=ISO_OP_POS+1;
    if (!count) return n==at+3 && iso_equal(s+at,"\"}\n",3) ? op : 0;
    const char field[]="\",\"args\":[";
    if (at+sizeof(field)-1>=n || !iso_equal(s+at,field,sizeof(field)-1)) return 0;
    at+=sizeof(field)-1;
    for (unsigned i=0;i<count;i++) {
        if (at>=n || s[at]<'0' || s[at]>'9') return 0;
        unsigned first=at;
        int value=0;
        while (at<n && s[at]>='0' && s[at]<='9') {
            if (at-first>=3) return 0;
            value=value*10+s[at++]-'0';
        }
        if (at-first>1 && s[first]=='0') return 0;
        int limit=op=='F'?15:op=='K'?255:op=='J'?31:op=='B'?ISO_FRAME_BYTES/ISO_FRAME_CHUNK-1:
                  (i%2?199:639);
        if ((op=='J' && !value) || value>limit || at>=n || s[at++]!=(i+1==count?']':',')) return 0;
        args[i]=value;
    }
    return n==at+2 && iso_equal(s+at,"}\n",2) ? op : 0;
}
#endif
