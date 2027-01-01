#define _POSIX_C_SOURCE 200809L
#include "vela.h"
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

typedef vela_value V;
typedef vela_engine E;
typedef vela_context C;
#define CHECK(x) do { if (!(x)) { \
    fprintf(stderr, "line %d failed %s\nlast error %s\n", __LINE__, #x, vela_error()); \
    exit(1); } } while (0)
#define ERROR(expr,code) do { CHECK(!(expr)); CHECK(strstr(vela_error(),code)); } while (0)
#define CALLBACK(fn) static V fn(C c, const V *a, size_t n, void *data)
#define BIND(e,key,count,fn) CHECK(vela_register(e,"",key,count,NULL,0,fn,NULL))
#define CALL(e,key) vela_call(e,key,NULL,0,0)
#define STR(c,s) vela_string(c,s,sizeof(s)-1)
static const char *dir, *ext, *grant[]={"a"};
static int hits;
static V saved, borrowed;
static C expired;

static void load(E e, const char *key) {
    char path[4096];
    int n=snprintf(path,sizeof path,"%s/%s.%s",dir,key,ext);
    CHECK(n>0 && (size_t)n<sizeof path && vela_load(e,path));
}
static void match(vela_span s,const void *p,size_t len) {
    CHECK(s.data && s.len==len && !memcmp(s.data,p,len));
}
static double num(C c,V v) { double x; CHECK(vela_as_number(c,v,&x)); return x; }
static void result(E e,V v,double want) {
    double x;
    CHECK(v && vela_read_number(e,v,&x) && x==want && vela_release(e,v));
}
static void truth(E e,V v) {
    int b;
    CHECK(v && vela_read_bool(e,v,&b) && b && vela_release(e,v));
}
static double add(double a,double b) { hits++; return a+b; }
static double sub(double a,double b) { hits++; return a-b; }
CALLBACK(shift) { CHECK(n==1); hits++; return vela_number(c,num(c,a[0])+*(int *)data); }
static void scripts(void) {
    uint8_t code;
    for (int i=0;i<5;i++) {
        E e=vela_new();
        hits=0;
        int one=1,minus=-1;
        if (i==0) {
            load(e,"plain");
        } else if (i==1) {
            CHECK(vela_register(e,"a.vela","f",1,NULL,0,shift,&one));
            CHECK(vela_register(e,"b.vela","f",1,NULL,0,shift,&minus));
            load(e,"modules");
        } else {
            CHECK(vela_register_f64_2(e,"sub",sub));
            ERROR(vela_register_f64_2(e,"sub",add),"E_BINDING");
            if (i==3) BIND(e,"add",1,shift);
            if (i==4) CHECK(vela_register_f64_2(e,"add",add));
            load(e,"extern");
        }
        CHECK(!hits);
        if (i==2 || i==3) {
            ERROR(vela_script(e,&code),i==2?"E_BINDING":"E_SIGNATURE");
            CHECK(strstr(vela_error(),"\"line\":3") && strstr(vela_error(),"add") && !hits);
            puts(vela_error());
        } else {
            CHECK(vela_script(e,&code) && !code);
            const char *s=i==1?"4\n2\n":"42\n42\n7\n";
            match(vela_output(e),s,strlen(s));
            CHECK(hits==(i==0?0:i==1?2:3));
        }
        CHECK(vela_close(e));
    }
    puts("plain extern modules OK 42/42/7 4/2");
}

static int flags;
CALLBACK(echo) {
    CHECK(n==1 && !data);
    V x=a[0];
    switch (vela_kind(c,x)) {
    case VELA_ARRAY: {
        V node=vela_get(c,x,"0");
        CHECK(vela_same(c,node,vela_get(c,x,"1")));
        CHECK(vela_same(c,node,vela_get(c,node,"self")));
        V id=vela_identity(c,node), i=vela_number(c,1), label=STR(c,"1");
        V left=vela_method(c,id,"child",&i,1),right=vela_method(c,id,"child",&label,1);
        CHECK(left && right && !vela_same(c,left,right));
        flags|=1; break;
    }
    case VELA_NUMBER: flags|=signbit(num(c,x))?2:4; break;
    case VELA_BOOL: { int b; CHECK(vela_as_bool(c,x,&b) && !b); flags|=8; break; }
    case VELA_NULL: flags|=16; break;
    case VELA_UNDEFINED: flags|=32; break;
    case VELA_IDENTITY: flags|=64; break;
    case VELA_STRING: {
        const char expected[]="中文😃\0";
        match(vela_as_string(c,x),expected,sizeof expected-1);
        flags|=128; return STR(c,expected);
    }
    default: break;
    }
    return x;
}
CALLBACK(copy_record) {
    CHECK(n==1 && !data);
    V v=vela_object(c);
    CHECK(vela_set(c,v,"color",vela_get(c,a[0],"color")));
    return v;
}
static E values_instance(void) {
    E e=vela_new();
    BIND(e,"echo",1,echo); BIND(e,"copy",1,copy_record);
    load(e,"values"); CHECK(vela_start(e)); return e;
}
static void values(void) {
    E e=values_instance(), other=values_instance();
    truth(e,CALL(e,"check")); CHECK(flags==255);
    V v=CALL(e,"object"); CHECK(v);
    ERROR(vela_call(other,"pass",&v,1,0),"E_HANDLE");
    CHECK(vela_release(e,vela_call(e,"pass",&v,1,0)));
    CHECK(vela_release(e,v));
    ERROR(vela_release(e,v),"E_HANDLE");
    ERROR(vela_call(e,"pass",&v,1,0),"E_HANDLE");
    v=CALL(e,"object"); CHECK(v && vela_reset(e));
    ERROR(vela_call(e,"pass",&v,1,0),"E_HANDLE");
    CHECK(vela_close(other) && vela_close(e));
    ERROR(vela_close(e),"E_HANDLE");
    puts("values OK cycle alias identity UTF-8 NUL handles");
}

CALLBACK(change) {
    (void)c; (void)a; (void)n; (void)data;
    hits++; return 0;
}
CALLBACK(paint) {
    CHECK(n>=1 && !data);
    V node=vela_get(c,a[0],"nested");
    vela_set(c,node,"color",STR(c,"blue"));
    return vela_fail(c,"paint failed after write");
}
static E writer(void) {
    E e=vela_new();
    CHECK(vela_register(e,"","change",2,grant,1,change,NULL));
    CHECK(vela_register(e,"","paint",1,grant,1,paint,NULL));
    BIND(e,"read",2,paint);
    load(e,"write"); CHECK(vela_start(e)); return e;
}
static void writes(void) {
    E e=writer(),other=writer();
    hits=0;
    ERROR(CALL(e,"direct"),"E_READONLY");
    ERROR(CALL(e,"nested"),"E_READONLY");
    CHECK(!hits);
    ERROR(CALL(e,"readonly"),"E_READONLY");
    match(vela_read_string(e,CALL(e,"color")),"red",3);
    ERROR(CALL(e,"write"),"paint failed after write");
    CHECK(strstr(vela_error(),"paint") && strstr(vela_error(),"\"line\":10"));
    match(vela_read_string(e,CALL(e,"color")),"blue",4);
    match(vela_read_string(other,CALL(other,"color")),"red",3);
    CHECK(vela_close(e) && vela_close(other));
    puts("write OK readonly nested alias failure isolation");
}
CALLBACK(save) {
    CHECK(n==1 && !data);
    expired=c; borrowed=a[0]; saved=vela_retain(c,borrowed);
    return vela_undefined(c);
}
CALLBACK(invoke) {
    CHECK(n==1 && !data);
    return vela_invoke(c,a[0],NULL,0);
}
static int cancel(void *data) { return ++*(int *)data>20; }
static E closures(void) {
    E e=vela_new();
    CHECK(vela_limit(e,"depth",32));
    BIND(e,"save",1,save); BIND(e,"invoke",1,invoke);
    load(e,"callbacks"); CHECK(vela_start(e)); return e;
}
static void callbacks(void) {
    E e=closures();
    CHECK(vela_release(e,CALL(e,"make")));
    ERROR(vela_kind(expired,borrowed),"E_HANDLE");
    ERROR(vela_apply(e,borrowed,NULL,0,0),"E_HANDLE");
    result(e,vela_apply(e,saved,NULL,0,0),11);
    result(e,vela_apply(e,saved,NULL,0,0),12);
    V registered=CALL(e,"registered"), closure=CALL(e,"closure");
    result(e,vela_apply(e,registered,&closure,1,0),42);
    result(e,vela_call(e,"forward",&registered,1,0),42);
    CHECK(vela_release(e,closure) && vela_release(e,registered));
    result(e,CALL(e,"roundtrip"),42);
    ERROR(CALL(e,"recurse"),"E_BUDGET");
    int polls=0;
    CHECK(vela_set_cancel(e,cancel,&polls));
    ERROR(CALL(e,"recurse"),"cancel");
    CHECK(vela_set_cancel(e,NULL,NULL));
    result(e,CALL(e,"roundtrip"),42);
    CHECK(vela_release(e,saved));
    ERROR(vela_apply(e,saved,NULL,0,0),"E_HANDLE");
    CHECK(vela_release(e,CALL(e,"make")) && vela_reset(e));
    ERROR(vela_apply(e,saved,NULL,0,0),"E_HANDLE");
    CHECK(vela_close(e));
    puts("callbacks OK closure 11/12 reentry 42 budget cancel release");
}

typedef struct { char kind; size_t offset,count; int shared,same,conflict; } Row;
static Row rows[]={
    {'f',0,4,1,1,1}, {'f',0,4,1,0,1}, {'f',12,2,1,0,1},
    {'H',14,2,1,0,1}, {'f',16,4,1,0,0}, {'f',8,0,1,0,0}, {'f',0,4,0,0,0}
};
static V pair[2];
static Row *row;
static int reads;
CALLBACK(build_views) {
    CHECK(!n && a && !data);
    unsigned char zeros[32]={0};
    V storage=vela_bytes(c,zeros,sizeof zeros);
    V first=vela_view(c,storage,'f',0,4);
    V backing=row->shared?storage:vela_bytes(c,zeros,sizeof zeros);
    V next=row->same?first:vela_view(c,backing,row->kind,row->offset,row->count);
    pair[0]=vela_retain(c,first);
    pair[1]=vela_retain(c,next);
    return vela_null(c);
}
static void check_view(C c,V v,char kind,size_t offset,size_t count) {
    size_t o,n;
    char k;
    CHECK(vela_view_info(c,v,&k,&o,&n) && k==kind && offset==o && count==n);
    vela_span s=vela_buffer(c,v,0,n,&k);
    unsigned char zeros[32]={0};
    CHECK(k==kind);
    match(s,zeros,n*(kind=='H'?2:4));
}
CALLBACK(observe) {
    CHECK(n==2 && !data);
    check_view(c,a[0],'f',0,4);
    check_view(c,a[1],row->kind,row->offset,row->count);
    CHECK(vela_same_storage(c,a[0],a[1])==row->shared);
    CHECK(vela_same(c,a[0],a[1])==row->same);
    reads++; return vela_array(c,a,n);
}
CALLBACK(touch) {
    CHECK(n==2 && a && !data);
    hits++; return vela_number(c,42);
}
static void views(void) {
    E e=vela_new();
    CHECK(vela_register(e,"","touch",2,grant,1,touch,NULL));
    BIND(e,"observe",2,observe);
    load(e,"views"); CHECK(vela_start(e));
    for (size_t i=0;i<sizeof rows/sizeof *rows;i++) {
        row=&rows[i]; hits=reads=0;
        CHECK(vela_release(e,vela_scope(e,build_views,NULL,0)));
        V v=vela_call(e,"conflict",pair,2,0);
        if (row->conflict) { ERROR(v,"E_READONLY"); }
        else result(e,v,42);
        CHECK(hits==!row->conflict);
        truth(e,vela_call(e,row->same?"readonly":"distinct",pair,2,0));
        CHECK(reads==1 && vela_release(e,pair[0]) && vela_release(e,pair[1]));
        printf("views %zu OK touch=%d observe=%d\n",i,hits,reads);
    }
    CHECK(vela_close(e));
    e=writer(); row=&rows[2]; hits=0;
    CHECK(vela_release(e,vela_scope(e,build_views,NULL,0)));
    ERROR(vela_call(e,"buffers",pair,2,0),"E_READONLY");
    CHECK(!hits && vela_close(e));
}

static float samples[96000];
static void fill(size_t count) {
    for (size_t i=0;i<count;i++) samples[i]=0.5f;
}
CALLBACK(batch_data) {
    CHECK(n==1 && !data);
    double x=num(c,a[0]);
    CHECK(x==12288 || x==96000);
    fill((size_t)x);
    return vela_typed(c,'f',samples,(size_t)x*sizeof(float));
}
CALLBACK(probe) {
    CHECK(n==1 && !data);
    size_t count,offset; char k;
    CHECK(vela_view_info(c,a[0],&k,&offset,&count) && k=='f' && !offset);
    CHECK(count==12288 || count==96000);
    vela_span s=vela_buffer(c,a[0],0,count,&k);
    CHECK(k=='f');
    match(s,samples,count*sizeof(float));
    return vela_number(c,(double)count);
}
CALLBACK(scalar) { CHECK(!n && a); return vela_number(c,*(double*)data); }
static E batches(void) {
    E e=vela_new();
    BIND(e,"data",1,batch_data); BIND(e,"probe",1,probe);
    load(e,"batch"); CHECK(vela_start(e)); return e;
}
static void batch(void) {
    E e=batches();
    for (int i=0;i<2;i++) {
        double count=i?96000:12288;
        V arg=vela_scope(e,scalar,&count,0);
        result(e,vela_call(e,"batch",&arg,1,0),count+1);
        CHECK(vela_release(e,arg));
    }
    CHECK(vela_close(e)); puts("batch OK 12289 96001");
}
CALLBACK(source) {
    CHECK(n==1 && !data);
    V v=vela_object(c);
    CHECK(vela_set(c,v,"sampleRate",vela_number(c,48000)));
    CHECK(vela_set(c,v,"channels",vela_number(c,2)));
    CHECK(vela_set(c,v,"frames",vela_number(c,3)));
    CHECK(vela_set(c,v,"read",a[0]));
    return v;
}
CALLBACK(read_pcm) {
    CHECK(n==2 && num(c,a[0])==1 && num(c,a[1])==2);
    hits++;
    float pcm[]={1,-1,.5f,-.5f,0,0};
    return vela_typed(c,'f',pcm+2,*(int*)data?0:4*sizeof(float));
}
static void audio(void) {
    for (int bad=0;bad<=1;bad++) {
        E e=vela_new(); hits=0;
        BIND(e,"source",1,source);
        CHECK(vela_register(e,"","read",2,NULL,0,read_pcm,&bad));
        load(e,"pcm");
        int ok=vela_audio(e,1./48000.,2./48000.,0);
        if (bad) { ERROR(ok,"E_AUDIO_SAMPLE"); }
        else {
            float expected[]={.5f,-.5f,0,0}; CHECK(ok);
            match(vela_output(e),expected,sizeof expected);
        }
        CHECK(hits==1 && vela_close(e));
    }
    puts("pcm OK 0.5 -0.5 0 0 bad-length rejected");
}
CALLBACK(make) {
    CHECK(n==2 && !data);
    V x=vela_number(c,4),hz=vela_number(c,440);
    V f=vela_invoke(c,a[0],&x,1);
    CHECK(vela_kind(c,f)==VELA_FRAGMENT);
    CHECK(vela_kind(c,vela_invoke(c,a[1],&hz,1))==VELA_WAVE);
    return f;
}
CALLBACK(once) {
    CHECK(c && n==1 && !data);
    hits++; return a[0];
}
static void media(void) {
    E e=vela_new();
    BIND(e,"make",2,make);
    load(e,"fragment"); CHECK(vela_svg(e));
    vela_span s=vela_output(e);
    int count=0;
    for (size_t i=0;i+7<=s.len;i++)
        if (!memcmp((const char *)s.data+i,"<circle",7)) count++;
    CHECK(count==2 && vela_close(e)); puts("fragment OK 2 circles");
    e=vela_new(); BIND(e,"once",1,once);
    hits=0; load(e,"media"); CHECK(!hits && vela_scene(e) && hits==2);
    int times[]={2,0,1,2};
    unsigned char first[16*8*4];
    for (int i=0;i<4;i++) {
        uint32_t size[2];
        CHECK(vela_frame(e,times[i],1,size));
        s=vela_output(e);
        CHECK(size[0]==16 && size[1]==8 && s.len==sizeof first && hits==2);
        if (!i) memcpy(first,s.data,s.len);
        if (i==1) CHECK(memcmp(first,s.data,s.len));
        if (i==3) match(s,first,s.len);
    }
    CHECK(vela_svg(e) && hits==4 && vela_close(e));
    puts("media OK 2/0/1/2 hits=2 export=2");
    if (!strcmp(ext,"vela")) {
        e=vela_new(); BIND(e,"once",1,once); hits=0;
        char path[4096]; snprintf(path,sizeof path,"%s/changing.vela",dir);
        ERROR(vela_load(e,path) && vela_scene(e),"E_STAGE_EFFECT");
        CHECK(!hits && vela_close(e));
        puts("changing OK hits=0");
    }
}


CALLBACK(extra_types) {
    CHECK(!n && a && data);
    E e=*(E *)data;
    ERROR(vela_close(e),"E_HANDLE");
    ERROR(vela_reset(e),"E_HANDLE");
    uint16_t unit=0xd800;
    V u=vela_utf16(c,&unit,1);
    CHECK(vela_kind(c,u)==VELA_UNITS);
    match(vela_units(c,u),&unit,2);
    V empty=vela_string(c,NULL,0);
    match(vela_as_string(c,empty),"",0);
    V bytes=vela_bytes(c,NULL,0);
    char k;
    match(vela_buffer(c,bytes,0,0,&k),"",0);
    CHECK(k=='B' && vela_kind(c,bytes)==VELA_BYTES);
    const char kinds[]="dHI";
    const size_t width[]={8,2,4};
    unsigned char zeros[16]={0};
    for (int i=0;i<3;i++) {
        V v=vela_typed(c,kinds[i],zeros,2*width[i]);
        CHECK(vela_kind(c,v)==VELA_TYPED);
        match(vela_buffer(c,v,1,1,&k),zeros,width[i]);
        CHECK(k==kinds[i]);
    }
    double ident[]={1,0,0,0,1,0,0,0,1};
    V m=vela_matrix(c,ident,9);
    CHECK(vela_kind(c,m)==VELA_MATRIX);
    match(vela_elements(c,vela_method(c,m,"T",NULL,0)),ident,sizeof ident);
    V d=STR(c,"M0 0L3 4");
    V p=vela_construct(c,"Path2D",&d,1);
    CHECK(vela_kind(c,p)==VELA_PATH2D && num(c,vela_method(c,p,"getTotalLength",NULL,0))==5);
    V map=vela_construct(c,"Map",NULL,0),args[]={p,m};
    CHECK(vela_kind(c,map)==VELA_COLLECTION);
    CHECK(vela_method(c,map,"set",args,2));
    CHECK(vela_same(c,m,vela_method(c,map,"get",&p,1)));
    V cursor=vela_method(c,map,"entries",NULL,0);
    CHECK(vela_kind(c,cursor)==VELA_CURSOR);
    return vela_null(c);
}
CALLBACK(invalid) {
    CHECK(!n && a);
    V ok=vela_null(c);
    float nan=NAN; char k;
    switch (*(int *)data) {
    case 0: vela_string(c,"\xff",1); break;
    case 1: vela_typed(c,'f',&nan,sizeof nan); break;
    case 2: vela_typed(c,'I',&nan,1); break;
    case 3: vela_number(c,INFINITY); break;
    case 4: vela_view(c,vela_bytes(c,NULL,0),'H',0,1); break;
    case 5: vela_buffer(c,vela_bytes(c,NULL,0),SIZE_MAX,1,&k); break;
    case 6: vela_array(c,NULL,1); break;
    case 7: vela_as_number(c,vela_number(c,1),NULL); break;
    case 8: vela_string(c,"",SIZE_MAX); break;
    case 9: vela_typed(c,'?',NULL,0); break;
    case 10: return 0;
    case 11: return borrowed;
    default: return vela_fail(c,"intentional C error");
    }
    return ok; /* a sticky error must win */
}
CALLBACK(move_point) {
    CHECK(n==1 && !data);
    CHECK(vela_set(c,a[0],"x",vela_number(c,9)));
    return vela_fail(c,"updated");
}
CALLBACK(inspect) {
    CHECK(!n && a);
    return vela_inspect(c,*(V*)data,vela_undefined(c));
}
CALLBACK(position) {
    CHECK(!n && a);
    V v=*(V*)data;
    const char *fields[]={"children","0","geometry","cx"};
    for (int i=0;i<4;i++) v=vela_get(c,v,fields[i]);
    return v;
}
CALLBACK(curve) {
    CHECK(n==1 && !data && vela_kind(c,a[0])==VELA_CURVE);
    return vela_method(c,a[0],"getLength",NULL,0);
}
static void boundaries(void) {
    ERROR(vela_load(0,NULL),"E_HANDLE");
    E e=vela_new();
    ERROR(vela_register_f64_2(e,"add",NULL),"E_INPUT");
    ERROR(vela_register_f64_2(e,NULL,add),"E_INPUT");
    ERROR(vela_register(e,"","a",0,NULL,1,echo,NULL),"E_INPUT");
    ERROR(vela_source(e,NULL,1),"E_INPUT");
    ERROR(vela_source(e,"\xff",1),"UTF-8");
    CHECK(!vela_source(e,NULL,0));
    const char src[]="vela! 0.9; import {catmullRom} from \"std:3d\";"
        "import {println} from \"std:io\";"
        "extern function move(a); extern function length(c);"
        "const state={x:2},alias=state;"
        "export function draw(){const x=alias.x;return fragment {circle! $x 1 1;};}"
        "export function fail(){println(7);move(state);}"
        "export function line(){return length(catmullRom([[0,0,0],[0,0,1]]));}";
    CHECK(vela_source(e,src,sizeof src-1));
    CHECK(vela_register(e,"","move",1,grant,1,move_point,NULL));
    BIND(e,"length",1,curve);
    CHECK(vela_start(e));
    CHECK(vela_release(e,vela_scope(e,extra_types,&e,0)));
    for (int i=0;i<=12;i++) {
        CHECK(!vela_scope(e,invalid,&i,0));
        CHECK(vela_error()[0]);
    }
    ERROR(vela_scope(e,NULL,NULL,0),"E_INPUT");
    ERROR(vela_call(e,"line",NULL,1,0),"E_INPUT");
    ERROR(vela_call(e,"line",NULL,0,NAN),"E_INPUT");
    result(e,CALL(e,"line"),1);
    V f=CALL(e,"draw"), old=vela_scope(e,inspect,&f,0);
    CHECK(old);
    ERROR(CALL(e,"fail"),"updated");
    CHECK(!vela_output(e).len);
    f=CALL(e,"draw");
    V current=vela_scope(e,inspect,&f,0);
    result(e,vela_scope(e,position,&old,0),2);
    result(e,vela_scope(e,position,&current,0),9);
    CHECK(vela_close(e));
    puts("C boundary OK UTF16 matrix Path2D map cursor curve sticky errors old=2 new=9");
}

/* Optional wall-time samples. Keep correctness checks and release in the
 * measured region. Direct C timings are controls, not VM-only estimates. */
static uint64_t nanos(void) {
    struct timespec t;
    CHECK(!clock_gettime(CLOCK_MONOTONIC,&t));
    return (uint64_t)t.tv_sec*1000000000+t.tv_nsec;
}
static double (*volatile direct_add)(double,double)=add;
static void (*volatile direct_fill)(size_t)=fill;
static int compare(const void *a,const void *b) {
    uint64_t x=*(const uint64_t *)a, y=*(const uint64_t *)b;
    return (x>y)-(x<y);
}
static void measure(const char *label,int loops,E e,V arg,double count) {
    uint64_t times[20];
    for (int i=-3;i<20;i++) {
        uint64_t start=nanos();
        for (int j=0;j<loops;j++) {
            if (!e && !count) { CHECK(direct_add(20,22)==42); }
            else if (!e) {
                direct_fill((size_t)count);
                CHECK(samples[0]+samples[(size_t)count-1]==1);
            } else if (count) result(e,vela_call(e,"batch",&arg,1,0),count+1);
            else if (arg) result(e,CALL(e,"roundtrip"),42);
            else result(e,CALL(e,"scalar"),42);
        }
        uint64_t elapsed=nanos()-start;
        printf("case=%s i=%d ns=%llu count=%d\n",label,i,(unsigned long long)elapsed,loops);
        if (i>=0) times[i]=elapsed;
    }
    qsort(times,20,sizeof *times,compare);
    printf("%s ns/op p50=%.2f p95=%.2f\n",label,(double)times[9]/loops,(double)times[18]/loops);
}
static void bench(void) {
    const char src[]="vela! 0.9; extern function add(a,b); export function scalar(){return add(20,22);}";
    E e=vela_new();
    CHECK(vela_register_f64_2(e,"add",add));
    CHECK(vela_source(e,src,sizeof src-1) && vela_start(e));
    measure("direct_add",100000,0,0,0);
    measure("scalar",1000,e,0,0);
    CHECK(vela_close(e));
    e=closures(); measure("closure",1000,e,1,0);
    CHECK(vela_close(e));
    for (int i=0;i<2;i++) {
        e=batches();
        double n=i?96000:12288;
        V arg=vela_scope(e,scalar,&n,0);
        CHECK(arg);
        measure(i?"direct_pcm":"direct_xyz",100,0,0,n);
        measure(i?"pcm":"xyz",100,e,arg,n);
        CHECK(vela_release(e,arg) && vela_close(e));
    }
}
static void stress(void) {
    for (int i=0;i<100;i++) {
        E e=closures();
        for (int j=0;j<1000;j++) {
            CHECK(vela_release(e,CALL(e,"make")));
            result(e,vela_apply(e,saved,NULL,0,0),11);
            CHECK(vela_release(e,saved));
        }
        CHECK(vela_close(e));
    }
    puts("100 engines 100000 retained closures invoked and released");
}
int main(int argc,char **argv) {
    CHECK(argc==3);
    dir=argv[1]; ext=argv[2];
    if (getenv("VELA_C_BENCH")) bench();
    else if (getenv("VELA_C_STRESS")) stress();
    else {
        scripts(); values(); writes(); callbacks(); views(); batch(); audio(); media();
        if (!strcmp(ext,"vela")) boundaries();
    }
    return 0;
}
