use super::*;
use templeos_compat::{host as tos_host, runtime as tos_runtime};

#[test]
fn hello_world() {
    tos_runtime::capture_begin();
    run_source(
        "hello.HC",
        "U0 Main()\n{\n  \"Hello world\\n\";\n}\nMain;\n",
    )
    .unwrap();
    let out = tos_runtime::capture_take().unwrap();
    assert_eq!(out, b"Hello world\n");
}

#[test]
fn registry_source_updates_bound_jit_globals() {
    tos_runtime::capture_begin();
    run_source(
        "registry.HC",
        r#"
RegDft("Tests/Score", "F64 saved_score=4.25;\n");
RegExe("Tests/Score");
"%0.2f ", saved_score;
RegWrite("Tests/Score", "F64 saved_score=%0.2f;\n", 7.5);
saved_score=0.0;
RegExe("Tests/Score");
"%0.2f\n", saved_score;
"#,
    )
    .unwrap();
    let out = tos_runtime::capture_take().unwrap();
    assert_eq!(out, b"4.25 7.50\n");
}

#[test]
fn templeos_shell_calls_accept_explicit_optional_arguments() {
    run_source(
        "shell_calls.HC",
        r#"
U0 Main()
{
  SettingsPush(NULL,0);
  MenuPush("File { Exit; }");
  AutoComplete(ON);
  WinBorder(ON,NULL);
  WinMax(NULL);
  DocCursor(ON,NULL);
  DocClear(NULL,FALSE);
  MenuPop;
  SettingsPop(NULL,0);
}
Main;
"#,
    )
    .unwrap();
}

#[test]
fn default_device_context_transform_is_callable_from_holyc() {
    tos_runtime::capture_begin();
    run_source(
        "dc_transform.HC",
        r#"
U0 Main()
{
  CDC *dc=DCNew(8,8,NULL,FALSE);
  I64 x=1,y=2,z=3;
  dc->x=10;
  dc->y=20;
  dc->z=30;
  DCTransform(dc,&x,&y,&z);
  "%d %d %d\n",x,y,z;
  DCDel(dc);
}
Main;
"#,
    )
    .unwrap();
    assert_eq!(tos_runtime::capture_take().unwrap(), b"11 22 33\n");
}

#[test]
fn three_dimensional_symmetry_and_arrows_are_callable_from_holyc() {
    tos_runtime::capture_begin();
    run_source(
        "graphics_3d_calls.HC",
        r#"
U0 Main()
{
  CDC *dc=DCNew(32,32,NULL,FALSE);
  dc->color=15;
  I64 symmetry=DCSymmetry3Set(dc,0,0,0,1,0,0,0,1,0);
  I64 changed=GrArrow3(dc,2,16,0,24,16,0,2.75,1,0);
  "%d %d\n",symmetry,changed>0;
  DCDel(dc);
}
Main;
"#,
    )
    .unwrap();
    assert_eq!(tos_runtime::capture_take().unwrap(), b"1 1\n");
}

#[test]
fn adjacent_strings_are_concatenated() {
    tos_runtime::capture_begin();
    run_source(
        "strings.HC",
        "U0 Main() { Print(\"Hello \" \"world\\n\"); } Main;",
    )
    .unwrap();
    let out = tos_runtime::capture_take().unwrap();
    assert_eq!(out, b"Hello world\n");
}

#[test]
fn add_and_print() {
    tos_runtime::capture_begin();
    run_source(
        "add.HC",
        "U0 Main()\n{\n  I64 x=2;\n  I64 y=3;\n  \"%d\\n\",x+y;\n}\nMain;\n",
    )
    .unwrap();
    let out = tos_runtime::capture_take().unwrap();
    assert_eq!(out, b"5\n");
}

#[test]
fn unsigned_high_bits_survive_arithmetic_and_comparisons() {
    tos_runtime::capture_begin();
    run_source(
        "unsigned.HC",
        r#"
U0 Main()
{
  U64 high=0x8000000000000000,all=0xFFFFFFFFFFFFFFFF;
  I64 signed=-8;
  "%d %d %d\n",all/2,all%3,high>>1;
  "%d %d %d %d\n",high>0,0<high<all,high>=all,high<=all;
  "%d %d %d\n",(all+0)/2,(high|0)>>1,(all(U64))%3;
  "%d %d %d\n",signed/2,signed%3,signed>>1;
  // HolyC's integer-to-float conversion stays signed, even for U64.
  "%d\n",all+0.0==-1.0;
}
Main;
"#,
    )
    .unwrap();
    assert_eq!(
        tos_runtime::capture_take().unwrap(),
        b"9223372036854775807 0 4611686018427387904\n1 1 0 1\n9223372036854775807 4611686018427387904 0\n-4 -2 -4\n1\n"
    );
}

#[test]
fn unsigned_compound_assignments_keep_their_operand_types() {
    tos_runtime::capture_begin();
    run_source(
        "unsigned_assign.HC",
        r#"
class Numbers { U64 high; U64 remainder; };
U0 Main()
{
  Numbers n={0x8000000000000000,0xFFFFFFFFFFFFFFFF};
  n.high>>=1;
  n.remainder%=3;
  U64 quotient=0xFFFFFFFFFFFFFFFF;
  quotient/=2;
  "%d %d %d\n",n.high,n.remainder,quotient;
  I64 mixed=-1;
  U8 divisor=3;
  mixed%=divisor;
  "%d\n",mixed;
  U8 small=255;
  I64 negative=-1;
  "%d %d\n",small<negative,negative>small;
  switch (quotient) {
case 0...0xFFFFFFFFFFFFFFFF: "unsigned range\n"; break;
default: "wrong range\n";
  }
}
Main;
"#,
    )
    .unwrap();
    assert_eq!(
        tos_runtime::capture_take().unwrap(),
        b"4611686018427387904 0 9223372036854775807\n0\n1 1\nunsigned range\n"
    );
}

#[test]
fn variadic_functions_receive_only_the_extra_arguments() {
    tos_runtime::capture_begin();
    run_source(
        "variadic.HC",
        r#"
I64 Sum(I64 bias=10,...)
{
  I64 total=bias;
  for (I64 i=0;i<argc;i++) total+=argv[i];
  return total;
}
I64 Empty(...) { return argc==0 && argv==NULL; }
I64 Recursive(I64 depth,...)
{
  I64 value=argv[0];
  if (depth) value+=Recursive(depth-1,argv[0]+1);
  return value;
}
"%d %d %d %d\n",Sum(),Sum(3,1,2,3),Sum(,4,5),Empty();
"%d\n",(*&Sum)(2,6,7);
"%d %d\n",Recursive(2,4),Sum(3,1,,3);
"#,
    )
    .unwrap();
    assert_eq!(
        tos_runtime::capture_take().unwrap(),
        b"10 9 19 1\n15\n15 7\n"
    );
}

#[test]
fn variadic_arguments_preserve_float_bits_and_nested_captures() {
    tos_runtime::capture_begin();
    run_source(
        "variadic_nested.HC",
        r#"
F64 SumF(...)
{
  F64 *values=argv,total=0.0;
  for (I64 i=0;i<argc;i++) total+=values[i];
  return total;
}
I64 Outer(I64 bias,...)
{
  I64 Inner() { return bias+argc+argv[0]+argv[1]; }
  return Inner();
}
"%0.2f %d\n",SumF(1.25,2.5,-0.5),Outer(3,4,5);
"#,
    )
    .unwrap();
    assert_eq!(tos_runtime::capture_take().unwrap(), b"3.25 14\n");
}

#[test]
fn local_statics_keep_storage_across_calls_and_module_runs() {
    let mut program = compile_source(
        "statics.HC",
        r#"
I64 init_calls;
I64 Init() { init_calls++; return 40; }
I64 Counter() { static I64 count=Init(); return ++count; }
I64 Other() { static I64 count=100; return ++count; }
I64 *Storage() { static I64 slots[2]={5,9}; return slots; }
F64 Step() { static F64 value=1.25; value+=0.5; return value; }
I64 *a=Storage(),*b=Storage();
a[1]++;
"%d %d %d %d %d %0.2f\n",Counter(),Counter(),Other(),init_calls,a==b,Step();
"%d %d\n",b[0],b[1];
"#,
    )
    .unwrap();
    tos_runtime::capture_begin();
    program.run().unwrap();
    program.run().unwrap();
    assert_eq!(
        tos_runtime::capture_take().unwrap(),
        b"41 42 101 1 1 1.75\n5 10\n43 44 102 1 1 2.25\n5 11\n"
    );
}

#[test]
fn nested_functions_share_the_parents_static_storage() {
    tos_runtime::capture_begin();
    run_source(
        "static_capture.HC",
        r#"
I64 Outer()
{
  static I64 count=2;
  I64 Inner()
  {
static I64 own=10;
count++;
return count+own++;
  }
  return Inner();
}
"%d %d\n",Outer(),Outer();
"#,
    )
    .unwrap();
    assert_eq!(tos_runtime::capture_take().unwrap(), b"13 15\n");
}

#[test]
fn if_while_for() {
    tos_runtime::capture_begin();
    run_source(
        "ctrl.HC",
        r#"
U0 Main()
{
  I64 i=0;
  I64 s=0;
  if (1)
s=s+1;
  while (i<3) {
s=s+i;
i++;
  }
  for (I64 j=0; j<2; j++)
s=s+10;
  for (i=0,j=2; i<2; i++,j--)
s=s+j;
  do {
s++;
  } while (s<30);
  "%d\n",s;
}
Main;
"#,
    )
    .unwrap();
    let out = tos_runtime::capture_take().unwrap();
    assert_eq!(out, b"30\n");
}

#[test]
fn switch_start_end_runs_shared_porches() {
    tos_runtime::capture_begin();
    run_source(
        "sub_switch.HC",
        r#"
U0 Main()
{
  I64 i,total=0;
  for (i=0;i<4;i++)
switch (i) {
  case 0: total+=1; break;
  start:
    total+=10;
    case 1: total+=100;  break;
    case 2: total+=1000; break;
  end:
    total+=10000;
    break;
}
  "%d\n",total;
}
Main;
"#,
    )
    .unwrap();
    assert_eq!(tos_runtime::capture_take().unwrap(), b"21121\n");
}

#[test]
fn function_args_and_return() {
    tos_runtime::capture_begin();
    run_source(
        "fun.HC",
        r#"
I64 Add(I64 a, I64 b)
{
  return a+b;
}
U0 Main()
{
  "%d\n",Add(20,22);
}
Main;
"#,
    )
    .unwrap();
    let out = tos_runtime::capture_take().unwrap();
    assert_eq!(out, b"42\n");
}

#[test]
fn register_hint_between_type_and_pointer() {
    run_source(
        "reg.HC",
        "class Node { I64 value; }; U0 Main() { Node reg *p=NULL; if (!p) return; } Main;",
    )
    .unwrap();
}

#[test]
fn calls_callback_stored_in_class_field() {
    tos_runtime::capture_begin();
    run_source(
        "callback.HC",
        r#"
U0 Move(CDC *dc,I64 *x,I64 *y,I64 *z) { (*x)++; (*y)+=2; (*z)+=3; }
U0 Main() {
  CDC dc;
  I64 x=1,y=2,z=3;
  dc.transform=&Move;
  (*dc.transform)(&dc,&x,&y,&z);
  "%d %d %d\n",x,y,z;
}
Main;
"#,
    )
    .unwrap();
    assert_eq!(tos_runtime::capture_take().unwrap(), b"2 4 6\n");
}

#[test]
fn integer_lane_views_are_addressable() {
    tos_runtime::capture_begin();
    run_source(
        "lanes.HC",
        r#"
U0 Main() {
  I64 packed=0;
  packed.u8[0]=17;
  packed.u8[1]=34;
  packed.i32[1]=-2;
  "%d %d %d\n",packed.u8[0],packed.u8[1],packed.i32[1];
}
Main;
"#,
    )
    .unwrap();
    assert_eq!(tos_runtime::capture_take().unwrap(), b"17 34 -2\n");
}

#[test]
fn logical_operators_short_circuit_rhs_evaluation() {
    tos_runtime::capture_begin();
    run_source(
        "short_circuit.HC",
        r#"
class Thing { I64 value; };
I64 calls=0;
I64 Hit() { calls++; return 1; }
U0 Main() {
  Thing *p=NULL;
  if (p && p->value) calls=99;
  if (0 && Hit) calls=98;
  if (1 || Hit) calls+=0;
  "%d\n",calls;
}
Main;
"#,
    )
    .unwrap();
    assert_eq!(tos_runtime::capture_take().unwrap(), b"0\n");
}

#[test]
fn typed_pointer_arithmetic_uses_element_stride() {
    tos_runtime::capture_begin();
    run_source(
        "pointer_arithmetic.HC",
        r#"
U0 Main() {
  I64 values[4]={10,20,30,40};
  I64 *p=&values[0];
  "%d ",*(p+2);
  p++;
  "%d ",*p;
  p+=2;
  "%d ",*p;
  p--;
  "%d %d\n",*p,p-&values[0];
}
Main;
"#,
    )
    .unwrap();
    assert_eq!(tos_runtime::capture_take().unwrap(), b"30 20 40 30 2\n");
}

#[test]
fn talons_compiles_initializes_and_reaches_input() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let source = root.join("TempleOS/Demo/Games/Talons.HC");
    if !source.exists() {
        return;
    }
    let opts = CompileOptions {
        system_root: Some(root.join("TempleOS")),
        ..CompileOptions::default()
    };
    tos_runtime::capture_begin();
    run_file(&source, &opts).unwrap();
    let output = tos_runtime::capture_take().unwrap();
    assert!(
        output
            .windows(b"Initializing...".len())
            .any(|part| part == b"Initializing...")
    );
    assert_eq!(tos_host::frames_presented(), 12);
    let framebuffer = tos_host::framebuffer_rgb();
    assert_eq!(
        framebuffer.len(),
        tos_host::DEFAULT_WIDTH as usize * tos_host::DEFAULT_HEIGHT as usize * 3
    );
    assert!(
        framebuffer
            .as_chunks::<3>()
            .0
            .iter()
            .any(|pixel| *pixel != [0, 0, 0])
    );
    let colors = framebuffer
        .as_chunks::<3>()
        .0
        .iter()
        .collect::<std::collections::HashSet<_>>();
    assert!(
        colors.len() >= 5,
        "expected terrain, HUD, and sprite colors; got {colors:?}"
    );
    let water_pixels = framebuffer
        .as_chunks::<3>()
        .0
        .iter()
        .filter(|pixel| **pixel == [0x00, 0x00, 0xAA])
        .count();
    assert!(
        water_pixels > 1_000,
        "expected a substantial rendered water/terrain polygon, got {water_pixels} blue pixels"
    );
}

#[test]
fn mixed_float_arithmetic_and_comparisons() {
    tos_runtime::capture_begin();
    run_source(
        "float.HC",
        r#"
F64 Calc()
{
  F64 x=1.5;
  x+=2;
  return -x*2+8;
}
U0 Main()
{
  F64 value=Calc;
  if (0.5<value<2.0)
"%d\n",ToI64(value);
}
Main;
"#,
    )
    .unwrap();
    let out = tos_runtime::capture_take().unwrap();
    assert_eq!(out, b"1\n");
}

#[test]
fn chained_compare_and_define() {
    tos_runtime::capture_begin();
    run_source(
        "cmp.HC",
        r#"
#define LO 5
U0 Main()
{
  I64 age=13;
  if (LO<=age<20)
"teen\n";
  else
"no\n";
}
Main;
"#,
    )
    .unwrap();
    let out = tos_runtime::capture_take().unwrap();
    assert_eq!(out, b"teen\n");
}

#[test]
fn include_and_file() {
    tos_runtime::capture_begin();
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/holyc/inc_main.HC");
    run_file(&path, &CompileOptions::default()).unwrap();
    let out = tos_runtime::capture_take().unwrap();
    assert_eq!(out, b"included\n");
}

#[test]
fn class_fields_packed() {
    tos_runtime::capture_begin();
    run_source(
        "pt.HC",
        r#"
class Point
{
  I64 x,y;
};
U0 Main()
{
  Point p;
  p.x=3;
  p.y=4;
  "%d %d %d\n",p.x,p.y,sizeof(Point);
}
Main;
"#,
    )
    .unwrap();
    let out = tos_runtime::capture_take().unwrap();
    assert_eq!(out, b"3 4 16\n");
}

#[test]
fn nested_packed_fields_arrays_and_offsets() {
    tos_runtime::capture_begin();
    run_source(
        "layout.HC",
        r#"
class Vec
{
  I16 x;
  U8 tag;
};
class Obj
{
  U8 lead;
  Vec pos;
  U8 samples[3];
};
U0 Main()
{
  Obj o;
  o.pos.x=-2;
  o.pos.tag=255;
  o.samples[1]=42;
  "%d %d %d %d %d\n",o.pos.x,o.pos.tag,o.samples[1],
    offset(Obj.pos),sizeof(Obj);
}
Main;
"#,
    )
    .unwrap();
    let out = tos_runtime::capture_take().unwrap();
    assert_eq!(out, b"-2 255 42 1 7\n");
}

#[test]
fn union_fields_overlap() {
    tos_runtime::capture_begin();
    run_source(
        "union.HC",
        r#"
union Word
{
  U32 whole;
  U8 lo;
};
U0 Main()
{
  Word w;
  w.whole=258;
  "%d %d\n",w.lo,sizeof(Word);
}
Main;
"#,
    )
    .unwrap();
    let out = tos_runtime::capture_take().unwrap();
    assert_eq!(out, b"2 4\n");
}

#[test]
fn heap_msize_and_bits() {
    tos_runtime::capture_begin();
    run_source(
        "heap.HC",
        r#"
U0 Main()
{
  U8 *p=MAlloc(10);
  "%d\n",MSize(p);
  Bts(p,0);
  "%d\n",Bt(p,0);
  Free(p);
}
Main;
"#,
    )
    .unwrap();
    let out = String::from_utf8(tos_runtime::capture_take().unwrap()).unwrap();
    let mut lines = out.lines();
    let sz: i64 = lines.next().unwrap().parse().unwrap();
    assert!(sz >= 10);
    assert_eq!(lines.next().unwrap(), "1");
}

#[test]
fn addressable_scalars_and_typed_indexing() {
    tos_runtime::capture_begin();
    run_source(
        "places.HC",
        r#"
U0 Main()
{
  I64 value=3;
  I64 *value_ptr=&value;
  U8 bytes[2];
  U8 *byte_ptr=bytes;
  *value_ptr=9;
  byte_ptr[1]=255;
  "%d %d\n",value,bytes[1];
}
Main;
"#,
    )
    .unwrap();
    let out = tos_runtime::capture_take().unwrap();
    assert_eq!(out, b"9 255\n");
}

#[test]
fn aggregate_initializers_and_multi_declarations() {
    tos_runtime::capture_begin();
    run_source(
        "init.HC",
        r#"
class Pair
{
  I16 x,y;
};
U0 Main()
{
  U8 a[3]={1,2,3},b[2]={4,5};
  Pair p={6,7};
  "%d %d %d %d\n",a[2],b[1],p.x,p.y;
}
Main;
"#,
    )
    .unwrap();
    let out = tos_runtime::capture_take().unwrap();
    assert_eq!(out, b"3 5 6 7\n");
}

#[test]
fn globals_are_shared_with_functions() {
    tos_runtime::capture_begin();
    run_source(
        "globals.HC",
        r#"
I64 counter=5;
U8 values[2]={10,20},other=3;
class GlobalPoint
{
  I64 x;
} point;
U0 Bump()
{
  counter++;
  values[1]+=2;
  point.x=9;
}
U0 Main()
{
  Bump;
  "%d %d %d %d\n",counter,values[1],other,point.x;
}
Main;
"#,
    )
    .unwrap();
    let out = tos_runtime::capture_take().unwrap();
    assert_eq!(out, b"6 22 3 9\n");
}

#[test]
fn module_globals_are_contiguous_in_source_order() {
    tos_runtime::capture_begin();
    run_source(
        "global_layout.HC",
        r#"
I64 first[2]={11,22};
I64 second[2]={33,44};
"%d %d\n",first[2],&second[0]-&first[0];
"#,
    )
    .unwrap();
    assert_eq!(tos_runtime::capture_take().unwrap(), b"33 2\n");
}

#[test]
fn circular_queue() {
    tos_runtime::capture_begin();
    run_source(
        "que.HC",
        r#"
class Node
{
  Node *next,*last;
  I64 val;
};
U0 Main()
{
  Node head;
  Node a;
  QueInit(&head);
  a.val=7;
  QueIns(&a,&head);
  Node *n=head.next;
  "%d\n",n->val;
}
Main;
"#,
    )
    .unwrap();
    let out = tos_runtime::capture_take().unwrap();
    assert_eq!(out, b"7\n");
}

#[test]
fn fs_pix_width() {
    tos_runtime::capture_begin();
    run_source(
        "fs.HC",
        r#"
U0 Main()
{
  "%d\n",Fs->pix_width;
}
Main;
"#,
    )
    .unwrap();
    let out = tos_runtime::capture_take().unwrap();
    assert_eq!(out, b"640\n");
}

#[test]
fn integer_and_float_power_use_real_exponents() {
    tos_runtime::capture_begin();
    run_source(
        "pow.HC",
        r#"
U0 Main()
{
  "%d %d %d ",2`8,3`3,(-2)`3;
  "%d\n",ToI64(2.0`3.0);
}
Main;
"#,
    )
    .unwrap();
    assert_eq!(tos_runtime::capture_take().unwrap(), b"256 27 -8 8\n");
}

#[test]
fn postfix_cast_bitcasts_f64_to_i64() {
    tos_runtime::capture_begin();
    run_source(
        "postfix_cast.HC",
        r#"
U0 Main()
{
  "%d %d %d\n",(π/32)(I64)!=0,TEXT_ROWS,CH_SPACE;
}
Main;
"#,
    )
    .unwrap();
    assert_eq!(tos_runtime::capture_take().unwrap(), b"1 60 32\n");
}

#[test]
fn print_repeats_aux_format_chars() {
    tos_runtime::capture_begin();
    run_source(
        "print_h.HC",
        r#"
U0 Main()
{
  "%h*c",3,'x';
  "\n";
}
Main;
"#,
    )
    .unwrap();
    assert_eq!(tos_runtime::capture_take().unwrap(), b"xxx\n");
}

#[test]
fn line_invokes_the_plot_callback() {
    tos_runtime::capture_begin();
    run_source(
        "line.HC",
        r#"
I64 n=0;
Bool Plot(U8 *,I64,I64,I64)
{
  n++;
  return TRUE;
}
U0 Main()
{
  Line(NULL,0,0,0,2,0,0,&Plot);
  "%d\n",n;
}
Main;
"#,
    )
    .unwrap();
    assert_eq!(tos_runtime::capture_take().unwrap(), b"3\n");
}

#[test]
fn goto_jumps_to_labels() {
    tos_runtime::capture_begin();
    run_source(
        "goto.HC",
        r#"
U0 Main()
{
  I64 x=0;
  goto skip;
  x=1;
skip:
  x+=2;
  "%d\n",x;
}
Main;
"#,
    )
    .unwrap();
    assert_eq!(tos_runtime::capture_take().unwrap(), b"2\n");
}

#[test]
fn try_catch_handles_throw_from_a_callee() {
    tos_runtime::capture_begin();
    run_source(
        "except.HC",
        r#"
U0 Boom()
{
  throw(7);
}
U0 Main()
{
  I64 x=1;
  try {
Boom;
x=99;
  } catch
x+=10;
  "%d\n",x;
}
Main;
"#,
    )
    .unwrap();
    assert_eq!(tos_runtime::capture_take().unwrap(), b"11\n");
}

#[test]
fn bare_defaulted_callee_is_a_call_in_a_declaration() {
    tos_runtime::capture_begin();
    run_source(
        "alias_decl.HC",
        r#"
U0 Main()
{
  CDC *dc=DCAlias;
  "%d\n",dc!=NULL;
  DCDel(dc);
}
Main;
"#,
    )
    .unwrap();
    assert_eq!(tos_runtime::capture_take().unwrap(), b"1\n");
}

#[test]
fn default_circle_and_fill_arguments_are_callable() {
    tos_runtime::capture_begin();
    run_source(
        "circle.HC",
        r#"
U0 Main()
{
  CDC *dc=DCNew(48,48,NULL,FALSE);
  dc->color=15;
  dc->thick=2;
  I64 changed=GrCircle3(dc,24,24,0,10);
  "%d\n",changed>0;
  DCDel(dc);
}
Main;
"#,
    )
    .unwrap();
    assert_eq!(tos_runtime::capture_take().unwrap(), b"1\n");
}

#[test]
fn nested_function_reads_and_writes_outer_locals() {
    tos_runtime::capture_begin();
    run_source(
        "nested.HC",
        r#"
U0 Main()
{
  I64 n=3;
  I64 Add()
  {
return n+1;
  }
  U0 Bump()
  {
n++;
  }
  Bump;
  "%d %d\n",Add,n;
}
Main;
"#,
    )
    .unwrap();
    assert_eq!(tos_runtime::capture_take().unwrap(), b"5 4\n");
}

#[test]
fn nested_function_pointer_keeps_outer_locals() {
    tos_runtime::capture_begin();
    run_source(
        "nested_ptr.HC",
        r#"
U0 Main()
{
  I64 n=7;
  I64 Get()
  {
return n;
  }
  "%d\n",(*&Get)();
}
Main;
"#,
    )
    .unwrap();
    assert_eq!(tos_runtime::capture_take().unwrap(), b"7\n");
}

#[test]
fn nested_function_sees_grandparent_locals() {
    tos_runtime::capture_begin();
    run_source(
        "nested_depth.HC",
        r#"
U0 Main()
{
  I64 a=10;
  U0 Mid()
  {
I64 b=2;
I64 Inner()
{
  return a+b;
}
"%d\n",Inner;
  }
  Mid;
}
Main;
"#,
    )
    .unwrap();
    assert_eq!(tos_runtime::capture_take().unwrap(), b"12\n");
}

#[test]
fn file_read_find_and_cd_stay_inside_project_root() {
    let root = std::env::temp_dir().join(format!("sanctum-holyc-fs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("sub")).unwrap();
    std::fs::write(root.join("note.TXT"), b"hello file").unwrap();
    std::fs::write(root.join("sub").join("inner.HC"), b"inner").unwrap();
    tos_host::set_file_roots(Some(root.clone()), None);
    tos_runtime::capture_begin();
    run_source(
        "files.HC",
        r#"
U0 Main()
{
  I64 size=0;
  U8 *s=FileRead("note.TXT",&size);
  "%s %d ",s,size;
  Free(s);
  CDirEntry de;
  "%d ",FileFind("note.TXT",&de);
  "%d ",Cd("sub");
  s=FileRead("inner.HC");
  "%s ",s;
  Free(s);
  Free(de.full_name);
  "%d\n",FileRead("../secret.TXT")==NULL;
}
Main;
"#,
    )
    .unwrap();
    assert_eq!(
        tos_runtime::capture_take().unwrap(),
        b"hello file 10 1 1 inner 1\n"
    );
    let _ = std::fs::remove_dir_all(root);
    tos_host::set_file_roots(None, None);
}

#[test]
fn file_read_opens_templeos_system_paths() {
    let templeos = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../TempleOS");
    let tic = templeos.join("Demo/Games/TicTacToe.HC");
    if !tic.is_file() {
        assert!(
            std::env::var_os("SANCTUM_REQUIRE_TEMPLEOS").is_none(),
            "SANCTUM_REQUIRE_TEMPLEOS is set but the TempleOS tree is absent"
        );
        eprintln!("skipping ::/ FileRead test: {} is absent", tic.display());
        return;
    }
    tos_host::set_file_roots(None, Some(templeos));
    tos_runtime::capture_begin();
    run_source(
        "system_file.HC",
        r#"
U0 Main()
{
  I64 size=0;
  U8 *s=FileRead("::/Demo/Games/TicTacToe.HC",&size);
  "%d %d\n",s!=NULL,size>20;
  Free(s);
}
Main;
"#,
    )
    .unwrap();
    assert_eq!(tos_runtime::capture_take().unwrap(), b"1 1\n");
    tos_host::set_file_roots(None, None);
}

fn temp_project(name: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("holyc-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    for (file, text) in files {
        std::fs::write(root.join(file), text).unwrap();
    }
    root
}

#[test]
fn errors_in_included_files_name_the_included_file() {
    let root = temp_project(
        "include-error",
        &[
            ("Main.HC", "#include \"Inc.HH\"\n\"ok\\n\";\n"),
            ("Inc.HH", "I64 x=1;\nI64 y=2;\nI64 z = ;\n"),
        ],
    );
    let error = compile_file(&root.join("Main.HC"), &CompileOptions::default())
        .err()
        .expect("the include has a syntax error")
        .to_string();
    let _ = std::fs::remove_dir_all(&root);
    assert!(error.contains("Inc.HH:3:9:"), "{error}");
}

/// Check the compatibility prelude on its own (an empty program).
fn prelude_sema() -> Sema {
    let mut session = new_session();
    let tokens = lex_buffer(&mut session, "empty.HC", "").unwrap();
    let mut ast = Parser::new(&tokens, "empty.HC", "").parse_module().unwrap();
    let mut sema = Sema::new("empty.HC", "");
    sema.run(&mut ast).unwrap();
    sema
}

#[test]
fn every_prelude_builtin_has_a_host_symbol() {
    let sema = prelude_sema();
    let symbols = templeos_compat::jit_symbols();
    let mut builtins = sema
        .functions
        .values()
        .filter(|function| function.is_builtin)
        .collect::<Vec<_>>();
    assert!(
        builtins.len() > 100,
        "the prelude declares the TempleOS API"
    );
    builtins.sort_by(|a, b| a.name.cmp(&b.name));
    let missing = builtins
        .iter()
        .filter(|function| !symbols.iter().any(|(name, _)| *name == function.link_name))
        .map(|function| format!("{} ({})", function.name, function.link_name))
        .collect::<Vec<_>>();
    assert!(
        missing.is_empty(),
        "builtins without a host symbol: {missing:?}"
    );
}

#[test]
fn prelude_class_layouts_match_the_native_abi() {
    use std::mem::{offset_of, size_of};
    use templeos_compat::abi;
    let sema = prelude_sema();
    let offset = |class: &str, member: &str| {
        let info = sema
            .classes
            .get(class)
            .unwrap_or_else(|| panic!("prelude lacks class {class}"));
        info.member(member)
            .unwrap_or_else(|| panic!("prelude lacks {class}.{member}"))
            .offset as usize
    };
    let size = |class: &str| sema.classes[class].size as usize;
    macro_rules! same_layout {
        ($class:literal, $rust:ty, whole: $whole:expr, [$($member:literal => $field:ident),* $(,)?]) => {
            $(assert_eq!(
                offset($class, $member),
                offset_of!($rust, $field),
                "{}.{} offset", $class, $member
            );)*
            if $whole {
                assert_eq!(size($class), size_of::<$rust>(), "{} size", $class);
            }
        };
    }
    same_layout!("CQue", abi::CQue, whole: true, ["next" => next, "last" => last]);
    same_layout!("CD3", abi::CD3, whole: true, ["x" => x, "y" => y, "z" => z]);
    same_layout!("CD3I32", abi::CD3I32, whole: true, ["x" => x, "y" => y, "z" => z]);
    same_layout!("CD3I64", abi::CD3I64, whole: true, ["x" => x, "y" => y, "z" => z]);
    same_layout!("CCPU", abi::CCPU, whole: true, ["num" => num, "idle_factor" => idle_factor]);
    same_layout!("CTask", abi::CTask, whole: true, [
        "addr" => addr, "pix_width" => pix_width, "pix_height" => pix_height,
        "draw_it" => draw_it, "task_end_cb" => task_end_cb, "song_task" => song_task,
        "animate_task" => animate_task, "pix_left" => pix_left, "pix_top" => pix_top,
        "text_attr" => text_attr,
    ]);
    same_layout!("CMsStateGlbls", abi::CMsStateGlbls, whole: true, [
        "pos" => pos, "pos_text" => pos_text, "presnap" => presnap, "offset" => offset,
        "scale" => scale, "speed" => speed, "timestamp" => timestamp, "dbl_time" => dbl_time,
        "left_dbl_time" => left_dbl_time, "right_dbl_time" => right_dbl_time, "lb" => lb,
        "rb" => rb, "show" => show, "has_wheel" => has_wheel, "left_dbl" => left_dbl,
        "left_down_sent" => left_down_sent, "right_dbl" => right_dbl,
        "right_down_sent" => right_down_sent,
    ]);
    same_layout!("CDirEntry", abi::CDirEntry, whole: true, [
        "next" => next, "parent" => parent, "sub" => sub, "full_name" => full_name,
        "user_data" => user_data, "user_data2" => user_data2, "attr" => attr, "name" => name,
        "clus" => clus, "size" => size, "datetime" => datetime,
    ]);
    same_layout!("CMusicGlbls", abi::CMusicGlbls, whole: true, [
        "cur_song" => cur_song, "cur_song_task" => cur_song_task, "octave" => octave,
        "note_len" => note_len, "note_map" => note_map, "mute" => mute,
        "meter_top" => meter_top, "meter_bottom" => meter_bottom, "tempo" => tempo,
        "stacatto_factor" => staccato_factor, "play_note_num" => play_note_num,
        "tM_correction" => tm_correction, "last_Beat" => last_beat, "last_tM" => last_tm,
    ]);
    // The prelude declares only the CDC members Sanctum implements: a prefix.
    same_layout!("CDC", abi::CDC, whole: false, [
        "width" => width, "height" => height, "flags" => flags, "color" => color, "r" => r,
        "x" => x, "y" => y, "z" => z, "thick" => thick, "transform" => transform,
        "body" => body, "depth_buf" => depth_buf, "ls" => ls,
    ]);
    assert_eq!(size("CMsStateGlbls"), abi::MS_STATE_SIZE);
}

#[test]
fn programs_without_statements_compile_and_run() {
    run_source("empty.HC", "").unwrap();
    run_source("only_fn.HC", "U0 F() {}\nI64 G() {}\n").unwrap();
}

#[test]
fn division_by_zero_throws_instead_of_trapping() {
    tos_runtime::capture_begin();
    run_source(
        "div_zero.HC",
        r#"
I64 Div(I64 a,I64 b) { return a/b; }
U0 Main()
{
  I64 zero=0,min=0x8000000000000000,minus=-1;
  U64 uzero=0;
  try { "%d\n",Div(7,zero); } catch "caught\n";
  try { "%d\n",9%zero; } catch "rem\n";
  try { I64 x=5; x/=uzero; } catch "assign\n";
  "%d %d\n",min/minus==min,min%minus;
}
Main;
"#,
    )
    .unwrap();
    assert_eq!(
        tos_runtime::capture_take().unwrap(),
        b"caught\nrem\nassign\n1 0\n"
    );
}

#[test]
fn preprocessor_conditionals_keep_following_statements() {
    tos_runtime::capture_begin();
    run_source(
        "conditionals.HC",
        "#define FOO 1\n#define TWICE FOO+FOO\n#ifdef FOO\n\"a\";\n#endif\n\"%d\\n\",TWICE;\n#if !defined(FOO)\n\"no\";\n#else\n\"b\\n\";\n#endif\n",
    )
    .unwrap();
    assert_eq!(tos_runtime::capture_take().unwrap(), b"a2\nb\n");
}
