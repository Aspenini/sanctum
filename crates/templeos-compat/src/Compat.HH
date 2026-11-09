// TempleOS API provided by the Sanctum compatibility layer.
//
// This header is the single description of what compiled HolyC can call.
// The compiler reads it before every program (`templeos_compat::PRELUDE`),
// and each `_extern SYMBOL` names the native implementation that
// `templeos_compat::jit_symbols()` exports. Class layouts here must match
// the `#[repr(C)]` structs in `tos-abi`; tests check both directions.
//
// Language-level constants (TRUE/FALSE/ON/OFF/NULL, pi, inf, F64_MAX) are
// built into the compiler. Everything below is TempleOS API. As in HolyC,
// omitted arguments without a default are passed as zero.

// ---------------------------------------------------------------- Constants

#define BLACK 0
#define BLUE 1
#define GREEN 2
#define CYAN 3
#define RED 4
#define PURPLE 5
#define BROWN 6
#define LTGRAY 7
#define DKGRAY 8
#define LTBLUE 9
#define LTGREEN 10
#define LTCYAN 11
#define LTRED 12
#define LTPURPLE 13
#define YELLOW 14
#define WHITE 15
#define TRANSPARENT 0xFF

#define ROPF_DITHER 0x40000000

#define DCF_NO_TRANSPARENTS 0x4
#define DCF_TRANSFORMATION 0x100
#define DCF_SYMMETRY 0x200
#define DCF_JUST_MIRROR 0x400
#define DCF_ALIAS 0x2000

#define RS_ATTR_DIR 0x10
#define RS_ATTR_COMPRESSED 0x400

#define FUF_RECURSE 0x1
#define FUF_SINGLE 0x200
#define FUF_JUST_DIRS 0x400
#define FUF_JUST_FILES 0x800
#define CDIR_FILENAME_LEN 38

#define SC_CURSOR_UP 0x48
#define SC_CURSOR_DOWN 0x50
#define SC_CURSOR_LEFT 0x4B
#define SC_CURSOR_RIGHT 0x4D
#define CH_ESC 0x1B
#define CH_SHIFT_ESC 0x1C
#define CH_SPACE 0x20

#define FONT_WIDTH 8
#define FONT_HEIGHT 8
#define GR_WIDTH 640
#define GR_HEIGHT 480
#define TEXT_ROWS 60
#define TEXT_COLS 80
#define JIFFY_FREQ 1000
#define MP_PROCESSORS_NUM 128
#define U16_MAX 0xFFFF
#define I64_MAX 0x7FFFFFFFFFFFFFFF

// ---------------------------------------------------------------- Classes
// Only the members Sanctum implements are declared; prefixes of the real
// TempleOS classes keep the same offsets.

class CQue
{
  CQue *next, *last;
};

class CD3
{
  F64 x, y, z;
};

class CD3I32
{
  I32 x, y, z;
};

class CD3I64
{
  I64 x, y, z;
};

class CTask
{
  CTask *addr;
  I64 pix_width, pix_height;
  U8 *draw_it;
  U8 *task_end_cb;
  CTask *song_task, *animate_task;
  I64 pix_left, pix_top;
  I64 text_attr;
};

class CCPU
{
  I64 num;
  F64 idle_factor;
};

class CDC
{
  I32 width, height;
  I32 flags;
  U32 color;
  I64 *r;
  I32 x, y, z;
  I32 thick;
  U8 *transform;
  U8 *body;
  I32 *depth_buf;
  CD3I32 ls;
};

class CDate
{
  U32 time;
  I32 date;
};

class CDirEntry
{
  CDirEntry *next, *parent, *sub;
  U8 *full_name;
  I64 user_data, user_data2;
  U16 attr;
  U8 name[CDIR_FILENAME_LEN];
  I64 clus, size;
  I64 datetime;
};

class CMsStateGlbls
{
  CD3I64 pos, pos_text, presnap, offset;
  CD3 scale;
  F64 speed;
  I64 timestamp;
  F64 dbl_time, left_dbl_time, right_dbl_time;
  U8 lb, rb, show, has_wheel, left_dbl, left_down_sent, right_dbl, right_down_sent;
};

class CWinMgrGlbls
{
  I64 updates;
  F64 ode_time, last_ode_time;
  F64 fps;
  F64 ideal_refresh_tS, last_refresh_tS;
  U8 *t;
  I64 show_menu;
  I64 grab_scroll, grab_scroll_closed;
};

class CMusicGlbls
{
  U8 *cur_song;
  CTask *cur_song_task;
  I64 octave;
  F64 note_len;
  U8 note_map[7];
  I64 mute;
  I64 meter_top, meter_bottom;
  F64 tempo, stacatto_factor;
  I64 play_note_num;
  F64 tM_correction, last_Beat, last_tM;
};

// ---------------------------------------------------------------- Globals
// Bound to the host by name after compilation (see `bind_globals`).

CMsStateGlbls ms;
CWinMgrGlbls winmgr;
CMusicGlbls music;

// ---------------------------------------------------------------- Output

_extern tos_Print U0 Print(U8 *fmt,...);
_extern tos_PutChars U0 PutChars(I64 ch);
_extern tos_PutExcept U0 PutExcept();
_extern tos_Exit U0 Exit();

// ---------------------------------------------------------------- Memory

_extern tos_MAlloc U8 *MAlloc(I64 size,U8 *task=NULL);
_extern tos_CAlloc U8 *CAlloc(I64 size,U8 *task=NULL);
_extern tos_Free U0 Free(U8 *ptr);
_extern tos_MSize I64 MSize(U8 *ptr);
_extern tos_MemCpy U8 *MemCpy(U8 *dst,U8 *src,I64 n);
_extern tos_MemSet U8 *MemSet(U8 *dst,I64 val,I64 n);
_extern tos_StrLen I64 StrLen(U8 *s);

_extern tos_QueInit U0 QueInit(U8 *head);
_extern tos_QueIns U0 QueIns(U8 *entry,U8 *pred);
_extern tos_QueRem U0 QueRem(U8 *entry);
_extern tos_QueDel U0 QueDel(U8 *head,I64 remove_first=FALSE);

_extern tos_Bt I64 Bt(U8 *field,I64 bit);
_extern tos_Bts I64 Bts(U8 *field,I64 bit);
_extern tos_Btr I64 Btr(U8 *field,I64 bit);
_extern tos_LBts I64 LBts(U8 *field,I64 bit);
_extern tos_LBtr I64 LBtr(U8 *field,I64 bit);

// ---------------------------------------------------------------- Math

_extern tos_ToI64 I64 ToI64(F64 x);
_extern tos_ToF64 F64 ToF64(I64 x);
_extern tos_ToBool I64 ToBool(I64 x);
_extern tos_Abs I64 Abs(I64 x);
_extern tos_SqrI64 I64 SqrI64(I64 x);
_extern tos_ClampI64 I64 ClampI64(I64 x,I64 lo,I64 hi);
_extern tos_RoundI64 I64 RoundI64(I64 num,I64 to);
_extern tos_SwapI64 U0 SwapI64(I64 *lhs,I64 *rhs);
_extern tos_Sin F64 Sin(F64 value);
_extern tos_Cos F64 Cos(F64 value);
_extern tos_Sqrt F64 Sqrt(F64 value);
_extern tos_ACos F64 ACos(F64 value);
_extern tos_Min F64 Min(F64 a,F64 b);
_extern tos_Max F64 Max(F64 a,F64 b);
_extern tos_Clamp F64 Clamp(F64 value,F64 lo,F64 hi);
_extern tos_Sign F64 Sign(F64 value);
_extern tos_Tri F64 Tri(F64 t,F64 period);
_extern tos_Saw F64 Saw(F64 t,F64 period);
_extern tos_Wrap F64 Wrap(F64 a,F64 base=-3.14159265358979323846);

_extern tos_D3Sub CD3 *D3Sub(CD3 *dst,CD3 *lhs,CD3 *rhs);
_extern tos_D3NormSqr F64 D3NormSqr(CD3 *value);
_extern tos_D3Unit CD3 *D3Unit(CD3 *value);

_extern tos_Mat4x4IdentEqu I64 *Mat4x4IdentEqu(I64 *r);
_extern tos_Mat4x4IdentNew I64 *Mat4x4IdentNew(CTask *task=NULL);
_extern tos_Mat4x4RotX I64 *Mat4x4RotX(I64 *r,F64 value);
_extern tos_Mat4x4RotZ I64 *Mat4x4RotZ(I64 *r,F64 value);
_extern tos_Mat4x4Scale I64 *Mat4x4Scale(I64 *r,F64 value);
_extern tos_Mat4x4MulXYZ U0 Mat4x4MulXYZ(I64 *r,I64 *x,I64 *y,I64 *z);
_extern tos_Mat4x4TranslationEqu I64 *Mat4x4TranslationEqu(I64 *r,I64 x,I64 y,I64 z);
_extern tos_Mat4x4TranslationAdd I64 *Mat4x4TranslationAdd(I64 *r,I64 x,I64 y,I64 z);
_extern tos_Mat4x4MulMat4x4Equ I64 *Mat4x4MulMat4x4Equ(I64 *dst,I64 *m1,I64 *m2);

_extern tos_Rand F64 Rand();
_extern tos_RandU16 I64 RandU16();
_extern tos_RandU32 I64 RandU32();
_extern tos_RandI16 I64 RandI16();
_extern tos_RandI64 I64 RandI64();
_extern tos_RandU64 I64 RandU64();
_extern tos_Seed I64 Seed(I64 seed=0,CTask *task=NULL);

// ---------------------------------------------------------------- Time and tasks

_extern tos_tS F64 tS();
_extern tos_Jiffies I64 Jiffies();
_extern tos_Blink I64 Blink();
_extern tos_Sleep U0 Sleep(I64 ms);
_extern tos_Yield U0 Yield();
_extern tos_Fs CTask *Fs();
_extern tos_Gs CCPU *Gs();
_extern tos_mp_cnt I64 mp_cnt();
_extern tos_Spawn CTask *Spawn(U8 *fp_start_addr,U8 *data=NULL,U8 *task_name=NULL,
    I64 target_cpu=-1,CTask *parent=NULL,I64 stk_size=0,I64 flags=1);

// ---------------------------------------------------------------- Shell and windows

_extern tos_SettingsPush U8 *SettingsPush(CTask *task=NULL,I64 flags=0);
_extern tos_SettingsPop U0 SettingsPop(CTask *task=NULL,I64 flags=0);
_extern tos_MenuPush U8 *MenuPush(U8 *menu);
_extern tos_MenuPop U0 MenuPop();
_extern tos_AutoComplete I64 AutoComplete(I64 enabled=OFF);
_extern tos_WinBorder I64 WinBorder(I64 enabled=OFF,CTask *task=NULL);
_extern tos_WinMax U0 WinMax(CTask *task=NULL);
_extern tos_DocCursor I64 DocCursor(I64 show=OFF,U8 *doc=NULL);
_extern tos_DocClear U0 DocClear(U8 *doc=NULL,I64 clear_holds=FALSE);
_extern tos_Refresh U0 Refresh();

// ---------------------------------------------------------------- Input

_extern tos_ScanKey I64 ScanKey(I64 *ch=NULL,I64 *scan_code=NULL,I64 echo=FALSE);
_extern tos_GetKey I64 GetKey(I64 *scan_code=NULL,I64 echo=FALSE,I64 raw_cursor=FALSE);

// ---------------------------------------------------------------- Sound

_extern tos_Snd U0 Snd(I64 ona=0);
_extern tos_Beep U0 Beep(I64 ona=62,I64 busy=FALSE);
_extern tos_Noise CTask *Noise(I64 ms,F64 min_ona,F64 max_ona);
_extern tos_Play U0 Play(U8 *song,U8 *words=NULL);
_extern tos_MusicSettingsRst U0 MusicSettingsRst();
_extern tos_SndTaskEndCB U0 SndTaskEndCB();

// ---------------------------------------------------------------- Registry

_extern tos_RegDft I64 RegDft(U8 *path,U8 *defaults);
_extern tos_RegExe I64 RegExe(U8 *path);
_extern tos_RegWrite I64 RegWrite(U8 *path,U8 *fmt,F64 value);

// ---------------------------------------------------------------- Files (read-only)

_extern tos_FileRead U8 *FileRead(U8 *filename,I64 *size=NULL,I64 *attr=NULL);
_extern tos_FileFind I64 FileFind(U8 *filename,CDirEntry *de=NULL,I64 fuf_flags=0);
_extern tos_FilesFind CDirEntry *FilesFind(U8 *mask,I64 fuf_flags=0);
_extern tos_DirEntryDel U0 DirEntryDel(CDirEntry *de);
_extern tos_DirEntryDel2 U0 DirEntryDel2(CDirEntry *de);
_extern tos_DirTreeDel U0 DirTreeDel(CDirEntry *de);
_extern tos_DirTreeDel2 U0 DirTreeDel2(CDirEntry *de);
_extern tos_Cd I64 Cd(U8 *dirname=NULL,I64 make_dirs=FALSE);
_extern tos_IsDir I64 IsDir(U8 *name);
_extern tos_DirCur U8 *DirCur(CTask *task=NULL,CTask *mem_task=NULL);

// ---------------------------------------------------------------- Graphics

_extern tos_DCNew CDC *DCNew(I64 width,I64 height,CTask *task=NULL,I64 null_bitmap=FALSE);
_extern tos_DCAlias CDC *DCAlias(CDC *dc=NULL,CTask *task=NULL);
_extern tos_DCDel U0 DCDel(CDC *dc);
_extern tos_DCFill U0 DCFill(CDC *dc=NULL,I64 color=TRANSPARENT);
_extern tos_DCDepthBufAlloc I32 *DCDepthBufAlloc(CDC *dc);
_extern tos_DCDepthBufRst I32 *DCDepthBufRst(CDC *dc);
_extern tos_DCMat4x4Set U0 DCMat4x4Set(CDC *dc,I64 *r);
_extern tos_DCTransform U0 DCTransform(CDC *dc,I64 *x,I64 *y,I64 *z);
_extern tos_DCSymmetrySet I64 DCSymmetrySet(CDC *dc,I64 x1,I64 y1,I64 x2,I64 y2);
_extern tos_DCSymmetry3Set I64 DCSymmetry3Set(CDC *dc,I64 x1,I64 y1,I64 z1,
    I64 x2,I64 y2,I64 z2,I64 x3,I64 y3,I64 z3);
_extern tos_DCClipLine I64 DCClipLine(CDC *dc,I64 *x1,I64 *y1,I64 *x2,I64 *y2,
    I64 width=0,I64 height=0);

_extern tos_GrPlot3 I64 GrPlot3(CDC *dc,I64 x,I64 y,I64 z);
_extern tos_GrPeek I64 GrPeek(CDC *dc,I64 x,I64 y);
_extern tos_GrLine I64 GrLine(CDC *dc,I64 x1,I64 y1,I64 x2,I64 y2,I64 step=1,I64 first=0);
_extern tos_GrLine3 I64 GrLine3(CDC *dc,I64 x1,I64 y1,I64 z1,I64 x2,I64 y2,I64 z2,
    I64 step=1,I64 first=0);
_extern tos_Line I64 Line(U8 *aux,I64 x1,I64 y1,I64 z1,I64 x2,I64 y2,I64 z2,
    U8 *fp_plot,I64 step=1,I64 first=0);
_extern tos_GrCircle3 I64 GrCircle3(CDC *dc,I64 cx,I64 cy,I64 cz,I64 radius,
    I64 step=1,F64 start_radians=0.0,F64 len_radians=6.28318530717958647692);
_extern tos_GrArrow3 I64 GrArrow3(CDC *dc,I64 x1,I64 y1,I64 z1,I64 x2,I64 y2,I64 z2,
    F64 width,I64 step,I64 first);
_extern tos_GrFillPoly3 I64 GrFillPoly3(CDC *dc,I64 n,CD3I32 *poly);
_extern tos_GrBlot I64 GrBlot(CDC *dc,I64 x,I64 y,CDC *image);
_extern tos_GrPrint I64 GrPrint(CDC *dc,I64 x,I64 y,U8 *fmt,...);

_extern tos_Sprite3 U0 Sprite3(CDC *dc,I64 x,I64 y,I64 z,U8 *elems,I64 just_one_elem=FALSE);
_extern tos_Sprite3B U0 Sprite3B(CDC *dc,I64 x,I64 y,I64 z,U8 *elems);
_extern tos_Sprite3Mat4x4B U0 Sprite3Mat4x4B(CDC *dc,I64 x,I64 y,I64 z,U8 *elems,I64 *m);
_extern tos_Sprite2DC CDC *Sprite2DC(U8 *elems);
_extern tos_SpriteInterpolate U8 *SpriteInterpolate(F64 t,U8 *a,U8 *b);
_extern tos_SpriteTransform U8 *SpriteTransform(U8 *elems,I64 *r);
