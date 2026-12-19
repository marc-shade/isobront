/* The tracker edits the sequencer's own SMF events. Nothing is sent to the
   recorder by selecting a cell, editing a note or changing the pattern. */
static int tracker_lane,tracker_row;
typedef struct { int key,vel,gate,late,hits; } TrackerStep;
static TrackerStep brush={60,104,5,0,1};
static const Byte tracker_defaults[8]={60,60,60,60,29,41,53,65};
static const char tracker_names[8][9]={"1 KICK","2 SNARE","3 HATS","4 BREAK","5 SUB","6 REESE","7 KEYS","8 AIR"};

static int attack(const Event *e,int ch) {return e->status==144+ch && e->b;}
static int matching_off(int i) {
    const Event *e=song->events+i;
    for(int j=i+1;j<song->count;j++) {
        const Event *p=song->events+j;
        if(p->a==e->a && (p->status&15)==(e->status&15) && (p->status&224)==128)
            return p->status>=144 && p->b ? -1 : j;
    }
    return -1;
}

/* Only a single strike or an evenly spaced two/three-hit roll can be
   overwritten. Keep chords, irregular fills and unterminated notes intact. */
static int read_step(int at,int ch,TrackerStep *s,int *index) {
    int n=0;
    for(int i=lower_event(song,at);i<song->count && song->events[i].tick<at+6;i++) {
        const Event *e=song->events+i;
        if(!attack(e,ch)) continue;
        int off=matching_off(i);
        if(n>=3 || off<0) return -1;
        int length=song->events[off].tick-e->tick;
        if(length<1 || length>95) return -1;
        if(!n) *s=(TrackerStep){e->a,e->b,length,e->tick-at,1};
        if(e->a!=s->key || e->b!=s->vel || length!=s->gate) return -1;
        index[2*n]=i;index[2*n+1]=off;n++;
    }
    if(n>1) {
        int gap=n==2?3:2;
        if(s->gate!=gap-1 || s->late) return -1;
        for(int j=1;j<n;j++) if(song->events[index[2*j]].tick!=at+gap*j) return -1;
        s->hits=n;
    }
    return n;
}

static void pitch_name(char *text,int key) {
    static const char notes[]="C-C#D-D#E-F-F#G-G#A-A#B-";
    text[0]=notes[2*(key%12)];text[1]=notes[2*(key%12)+1];
    text[2]=key<12?'-':'0'+key/12-1;
    text[3]=key<12?'1':0;text[4]=0;
}

static void tracker_pick(int bar) {
    int where[6]; TrackerStep cell;
    int n=read_step(bar*BAR+tracker_row*6,tracker_lane,&cell,where);
    if(n>0) brush=cell;
    if(n<0) notice="Complex MIDI cell protected. Use the note editor.";
    else if(tracker_lane==3) notice="Break: keys 60-75 slice 1-16, 76-91 reversed. Enter to write.";
    else notice="Arrows select. Enter writes. Del clears. D delay, X roll.";
}

static void write_step(int bar,int erase) {
    if(playing || waiting_clock || recording_requested) {
        notice="Stop before editing the tracker.";return;
    }
    int at=bar*BAR+6*tracker_row,idx[6]; TrackerStep old;
    int count=read_step(at,tracker_lane,&old,idx);
    if(count<0) {notice="Complex MIDI cell protected.";return;}
    if(!count && erase) {notice="Cell already empty.";return;}
    int hits=erase?0:brush.hits;
    if(song->count+2*(hits-count)>MAX_EVENTS) {notice="Sequence full.";return;}
    int gap=hits==3?2:3,start=at+(hits>1?0:brush.late);
    int length=hits>1?gap-1:brush.gate;
    int last=start+(hits-1)*gap+length;
    if(hits) {
        if(last>=song->bars*BAR) {notice="Shorten the gate at the end of the song.";return;}
        /* Don't steal a release from a neighbouring strike of this key. */
        for(int i=0;i<song->count && song->events[i].tick<=last;i++) {
            const Event *e=song->events+i;
            if(e->a!=brush.key || !attack(e,tracker_lane) || (e->tick>=at && e->tick<at+6)) continue;
            int end=matching_off(i);
            if(end<0 || song->events[end].tick>start || e->tick==last) {
                notice="Overlapping key. Shorten the gate first.";return;
            }
        }
    }
    int keep=0,cut=0;
    for(int i=0;i<song->count;i++) {
        if(cut<2*count && i==idx[cut]) cut++;
        else {if(i!=keep) song->events[keep]=song->events[i];keep++;}
    }
    song->count=keep;
    for(int i=0;i<hits;i++) {
        int t=start+i*gap;
        insert_event(song,t,144+tracker_lane,brush.key,brush.vel);
        insert_event(song,t+length,128+tracker_lane,brush.key,0);
    }
    dirty=1;notice=erase?"Cell cleared.":"Step written to MIDI song.";
}

static void select_cell(int bar,int next,int r) {
    if(tracker_lane!=next) brush=(TrackerStep){tracker_defaults[next],104,5,0,1};
    tracker_lane=next;tracker_row=r;tracker_pick(bar);
}

static void tracker_draw(int bar) {
    char pitch[5];
    box(0,24,640,11,2);label(5,26,"TRACKER",0);
    label(78,26,"<     >",0);number(95,26,bar+1,0);
    label(153,26,"BPM",0);number(185,26,song->bpm,0);
    label(245,26,"Copy    Paste   Jungle   Trip Hop   Session",0);
    label(4,37,"ROW",1);
    for(int c=0;c<8;c++) {
        int x=36+75*c;
        if(c==tracker_lane) box(x,36,74,9,1);
        label(x+3,37,tracker_names[c],c==tracker_lane?0:1);
    }
    int cols[8],roll[8];
    int i=lower_event(song,bar*BAR);
    for(int r=0;r<16;r++) {
        if(!(r&3)) buffer_midi_input();
        int y=46+r*8;
        for(int c=0;c<8;c++) {cols[c]=-1;roll[c]=0;}
        while(i<song->count && song->events[i].tick<bar*BAR+6*(r+1)) {
            const Event *e=song->events+i;
            int c=e->status&15;
            if(c<8 && attack(e,c)) {if(cols[c]<0) cols[c]=i;roll[c]++;}
            i++;
        }
        if(!(r&3)) box(0,y,33,8,2);
        number(6,y,r+1,!(r&3)?0:1);
        for(int c=0;c<8;c++) {
            int x=36+75*c,sel=r==tracker_row && c==tracker_lane,ink=sel?0:1;
            if(sel) box(x,y,74,8,3);
            if(cols[c]<0) {label(x+3,y,"...",sel?0:2);continue;}
            const Event *e=song->events+cols[c];
            pitch_name(pitch,e->a);label(x+3,y,pitch,ink);
            number(x+36,y,e->b,ink);
            if(roll[c]>1) label(x+62,y,"*",ink);
            else if(e->tick%6) label(x+62,y,">",ink);
        }
    }
    box(0,175,640,12,1);
    pitch_name(pitch,brush.key);
    label(3,177,"-     +  V-     +  G-     +  D    X    Write   Clear   <   >",0);
    label(15,177,pitch,0);number(97,177,brush.vel,0);number(177,177,brush.gate,0);
    number(251,177,brush.late,0);number(291,177,brush.hits,0);
    label(505,177,"[] Vel  ,. Gate",0);
}

static void page_bar(int *bar,int by) {
    *bar=clamp(*bar+by,0,song->bars-1);tracker_pick(*bar);
}

static int tracker_key(int raw,int *bar) {
    int scan=(raw>>8)&255,c=raw&255;
    if(c>='a' && c<='z') c-=32;
    if(scan==0x48 || scan==0x50) select_cell(*bar,tracker_lane,(tracker_row+(scan==0x48?15:1))%16);
    else if(scan==0x4b || scan==0x4d) select_cell(*bar,(tracker_lane+(scan==0x4b?7:1))%8,tracker_row);
    else if(c==13) write_step(*bar,0);
    else if(c==8 || c==127 || scan==0x53) write_step(*bar,1);
    else if(c=='+' || c=='=' || c=='-') brush.key=clamp(brush.key+(c=='-'?-1:1),0,127);
    else if(c=='[' || c==']') brush.vel=clamp(brush.vel+(c=='['?-1:1),1,127);
    else if(c==',' || c=='.') {brush.gate=clamp(brush.gate+(c==','?-1:1),1,95);brush.hits=1;}
    else if(c=='D') {brush.late=(brush.late+1)%6;brush.hits=1;}
    else if(c=='X') {
        brush.hits=brush.hits%3+1;brush.late=0;
        brush.gate=brush.hits==1?5:brush.hits==2?2:1;
    }
    else if(c=='<' || c=='>') page_bar(bar,c=='<'?-1:1);
    else if(c=='C' || c=='V' || c=='J' || c=='H') return c;
    else return 0;
    return 1;
}

static int tracker_click(int x,int y,int *bar) {
    if(y>=24 && y<35) {
        if(x>=70 && x<140) page_bar(bar,x<107?-1:1);
        if(x>=240 && x<300) return 'C';
        if(x>=300 && x<363) return 'V';
        if(x>=363 && x<437) return 'J';
        if(x>=437 && x<520) return 'H';
        if(x>=520) return 'M';
    }
    if(y>=46 && y<174 && x>=36 && x<636) select_cell(*bar,(x-36)/75,(y-46)/8);
    if(y>=175 && y<187 && x<500) {
        int k=x<32?'-':x<69?'+':x<106?'[':x<152?']':x<185?',':x<221?'.':
              x<265?'D':x<310?'X':x<371?13:x<432?127:x<461?'<':'>';
        return tracker_key(k,bar);
    }
    return 1;
}
