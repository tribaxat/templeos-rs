//Jobs, pop-ups, messages and <CTRL-ALT> keys in the kernel; test_kernel.py runs it and
//reads what it prints.
Adam("I64 g_adam=5;");
"adam:%d\n",Adam("g_adam+1;");
"popup:%d\n",PopUpPrint("6*7;");
CJob *j=TaskExe(adam_task,Fs,"3+4;",0);
"taskexe:%d\n",JobResGet(j);
"exeprint:%d\n",ExePrint("2+%d;",3);
//ExeFile with CCF_JUST_LOAD compiles, calls nothing, and returns 1, or 0 on an error;
//the reference machine prints "justload:1 15 0" too.
U8 *jl="RawPrint(0,\"ran\\n\");\nI64 JlFun(I64 x) {return x*3;}\n";
FileWrite("JlOk.HC",jl,StrLen(jl));
jl="I64 JlBad( {\n";
FileWrite("JlBad.HC",jl,StrLen(jl));
I64 jl_ok=ExeFile("JlOk.HC",CCF_JUST_LOAD);
I64 jl_bad=ExeFile("JlBad.HC",CCF_JUST_LOAD);
"justload:%d %d %d\n",jl_ok,JlFun(5),jl_bad;
//ExePutS, ExePrint and ExeFile give 0 for 'Compiler' and 'Break'; other exceptions pass,
//and ExePutS2 throws. Same lines as probes/ExeCatch.HC, which prints
//"execatch:0 0 0 0 3 0 EcFoo Compiler" on the reference machine.
U8 *ec="I64 EcBad( {\n";
FileWrite("EcBad.HC",ec,StrLen(ec));
I64 ec_f=ExeFile("EcBad.HC"),ec_m=ExeFile("EcNone.HC"),ec_p=ExePutS("I64 ( ;"),
    ec_b=ExePutS("Break;"),ec_r=ExePrint("1+%d;",2),ec_q=ExePrint("Break;"),ec_o=0,ec_2=0;
try ExePutS("throw('EcFoo');"); catch {ec_o=Fs->except_ch; Fs->catch_except=TRUE;}
try ExePutS2("I64 ( ;"); catch {ec_2=Fs->except_ch; Fs->catch_except=TRUE;}
"execatch:%d %d %d %d %d %d %c %c\n",ec_f,ec_m,ec_p,ec_b,ec_r,ec_q,ec_o,ec_2;
//The file name compile errors show (#266), read through __FILE__. Same lines as
//probes/ErrName.HC, which prints "errname:EnX.HC EnY.HC EnF ~/Tmp.DD.Z ~/Tmp.DD.Z"
//on the reference machine.
U8 *EnRel(U8 *n)
{
  I64 l=StrLen(Fs->cur_dir);
  if (n[1]==':') n+=2;
  if (!StrNCmp(n,Fs->cur_dir,l)) {
    n+=l;
    if (*n=='/') n++;
  }
  return n;
}
U8 *en_p,*en_2,*en_f,*en_e,*en_d,*en="U8 *en_f=__FILE__";
FileWrite("EnF.HC",en,StrLen(en));
ExePutS("en_p=__FILE__;","EnX.HC");
ExePutS2("en_2=__FILE__;","EnY.HC");
ExeFile("EnF");
ExePutS("en_e=#exe{StreamPrint(\"__FILE__ \");};","EnE.HC");
ExePutS("#define EN_D __FILE__ \nen_d=EN_D;","EnD.HC");
"errname:%s %s %s %s %s\n",EnRel(en_p),EnRel(en_2),EnRel(en_f),en_e,en_d;
//An error inside an expression prints the second line "Compiler Parse Error at" on the
//ExeCmdLine, LexExpression and Lex paths too, so error_cnt counts two (#274). Same lines
//as probes/ExceptErr.HC, which prints "excepterr:2 1 2 2 0" and "excepterr2:2" on the
//reference machine; test_kernel.py also checks the tokens of the 1+ and b[] lines.
I64 EeRun(U8 *src,I64 how)
{
  I64 res;
  CCmpCtrl *cc=CmpCtrlNew(src,CCF_DONT_FREE_BUF);
  try {
    Lex(cc);
    if (how==0) ExeCmdLine(cc);
    else if (how==1) LexExpression(cc);
  } catch
    Fs->catch_except=TRUE;
  res=cc->error_cnt;
  CmpCtrlDel(cc);
  return res;
}
"excepterr:%d %d %d %d %d\n",EeRun("1+;",0),EeRun("I64 ( ;",0),EeRun("1+",1),
      EeRun("#if 1+\n#endif\n",2),EeRun("2;",0);
//The token printed is where the parser stopped: "]" on both lines, on the line of the =.
"excepterr2:%d\n",EeRun("U0 EeF() {\nI64 b[\n]\n=\n{};\n}\n",0);
//A HeapLog hook that throws inside a kernel string function reaches the caller once the
//kernel has dropped its own buffer (#174). This covers the throw route of the allocation
//hook, not the free hook's. The count is the port's: the first allocation
//after arming is the kernel's try frame around MStrPrint's MAlloc, the second the string.
I64 hl_n=0,hl_c=0;
U0 HlThrow(U8 *a)
{
  no_warn a;
  if (hl_n && !--hl_n) throw('HlTest');
}
U8 *hl_old=ext[EXT_HEAPLOG_MALLOC],*hl_st=NULL;
ext[EXT_HEAPLOG_MALLOC]=&HlThrow;
LBts(&sys_semas[SEMA_HEAPLOG_ACTIVE],0);
try {hl_n=2; hl_st=MStrPrint("x%d",1);} catch {hl_c=Fs->except_ch; Fs->catch_except=TRUE;}
LBtr(&sys_semas[SEMA_HEAPLOG_ACTIVE],0);
ext[EXT_HEAPLOG_MALLOC]=hl_old;
"heaplogthrow:%c %d %d\n",hl_c,hl_st,hl_n;
U0 Waiter(I64)
{
  I64 a1,a2,code=GetMsg(&a1,&a2,1<<MSG_CMD);
  "msg:%d %d %d\n",code,a1,a2;
}
CTask *w=Spawn(&Waiter,NULL,"Waiter");
Sleep(20);
PostMsg(w,MSG_CMD,7,8);
Sleep(20);
U0 Looper(I64)
{
  while (TRUE) Sleep(1);
}
CTask *l=Spawn(&Looper,NULL,"Looper");
Sleep(20);
l->win_inhibit=0;
sys_focus_task=l;
LBts(sys_ctrl_alt_flags,CTRL_ALT_X);
Sleep(50);
"ctrlaltx:%d\n",TaskValidate(l);
U0 Catcher(I64)
{
  try
    while (TRUE) Sleep(1);
  catch {
    "caught:%c
",Fs->except_ch;
    Fs->catch_except=TRUE;
  }
}
CTask *b=Spawn(&Catcher,NULL,"Breaker");
Sleep(20);
b->win_inhibit=0;
sys_focus_task=b;
LBts(sys_ctrl_alt_flags,CTRL_ALT_C);
Sleep(50);
"ctrlaltc:%d\n",TaskValidate(b);
I64 caught=0;
try Break; catch {caught=Fs->except_ch; Fs->catch_except=TRUE;}
"break:%c\n",caught;
U0 EscWaiter(I64)
{
  I64 a1,a2;
  LBts(&Fs->task_flags,TASKf_BREAK_TO_SHIFT_ESC);
  GetMsg(&a1,&a2,1<<MSG_KEY_DOWN);
  "esc:%d\n",a1;
}
CTask *ew=Spawn(&EscWaiter,NULL,"EscWaiter");
Sleep(20);
ew->win_inhibit=0;
sys_focus_task=ew;
LBts(sys_ctrl_alt_flags,CTRL_ALT_C);
Sleep(50);
"escalive:%d\n",TaskValidate(ew);
//Cmp is a compile check: an AOT compile starts from an almost empty table, so the file
//includes its header as a .PRJ file does. The reference machine prints "cmp:0 1" too.
//Load with LDF_JUST_LOAD returns NULL here, since Cmp wrote no module (I30).
jl="#include \"/Kernel/KernelA.HH\"\nI64 CcFun(I64 x) {return x*3;}\n";
FileWrite("CcOk.HC",jl,StrLen(jl));
jl="#include \"/Kernel/KernelA.HH\"\nI64 CcBad( {\n";
FileWrite("CcBad.HC",jl,StrLen(jl));
I64 cc_ok=Cmp("CcOk.HC"),cc_bad=Cmp("CcBad.HC");
"cmp:%d %d\n",cc_ok,cc_bad;
"load:%d\n",Load("CcOk",LDF_JUST_LOAD);
//Step 5.2: names the suite needed; the reference machine prints the same lines.
//UEFI port: initial stacks must own whole 4 KiB pages, apart from JIT code. A grown stack
//keeps TaskStkNew's layout, the record at the MAlloc block (KTask.HC:101-104, I37).
I64 StkPages()
{
  CTaskStk *s=Fs->stk;
  return !(s(I64)&4095) && !(((&s->stk_base)(I64)+s->stk_size)&4095)
    && s->stk_size>=4096-sizeof(CTaskStk);
}
"stackpages:%d %d\n",StkPages,CallStkGrow(0x100000,0x4000,&StkPages);
I64 bad_stk_sizes[2]={-1,0x7FFFFFFFFFFFFFFF},bad_stk_i,bad_stk_count=0;
for (bad_stk_i=0;bad_stk_i<2;bad_stk_i++) {
  try CallStkGrow(0x100000,bad_stk_sizes[bad_stk_i],&StkPages);
  catch {
    if (Fs->except_ch=='OutMem') bad_stk_count++;
    Fs->catch_except=TRUE;
  }
}
"stackbounds:%d\n",bad_stk_count;
I64 prof_hits=0;
U0 ProfProbe(CTask *task)
{
  if (task==Fs) prof_hits++;
}
U8 *old_prof=Gs->profiler_timer_irq;
Gs->profiler_timer_irq=&ProfProbe;
Sleep(30);
Gs->profiler_timer_irq=old_prof;
"profiler:%d\n",prof_hits>0;
I64 a[4];
MemSetI64(a,0x1122334455667788,4);
"memset:%X %X\n",a[0],a[3];
I64 Rec(I64 n)
{
  if (n) return 1+CallStkGrow(0x800,0x100000,&Rec,n-1);
  return 0;
}
"grow:%d\n",Rec(100000);
//UEFI port: with a tiny threshold each grow starts with little stack left, and must leave
//the stack record below it as it was. 5.03 itself faults here: its grow needs more.
I64 Rec0(I64 n)
{
  if (n) return 1+CallStkGrow(0x100,0x100000,&Rec0,n-1);
  return 0;
}
//Arguments are evaluated right to left, so the result comes first, in its own statement.
I64 grow0_size=Fs->stk->stk_size,grow0_n=Rec0(100000);
"grow0:%d %d\n",grow0_n,Fs->stk->stk_size==grow0_size;
I64 R3(I64 n,I64 lo,I64 hi)
{
  if (lo<=n<hi) return 1+R3(n-1,lo,hi);
  else if (n) return R3(n-1,lo,hi);
  return 0;
}
"grow3:%d\n",CallStkGrow(0x100000,0x200000,&R3,20000,1000,2000);
//CallStkGrow's calling convention: 0 to 3 arguments with and without a grow (threshold 0
//never grows, 0x7FFFFFFF always does), the stack pointer after each call, a register
//variable across it, HashFind's address and a throw out of fp. Not through a function
//pointer: the pointer's type has no argpop, so 5.03 removes the arguments twice and faults.
I64 Sg0() {return 7;}
I64 Sg1(I64 a) {return a;}
I64 Sg2(I64 a,I64 b) {return a*10+b;}
I64 Sg3(I64 a,I64 b,I64 c) {return a*100+b*10+c;}
I64 SgThrow(I64 a) {throw('StkAbi');return a;}
I64 SgSum(I64 thr)
{
  I64 s=0,bad=0,rsp=GetRSP;
  s+=CallStkGrow(thr,0x10000,&Sg0);bad+=GetRSP!=rsp;
  s+=CallStkGrow(thr,0x10000,&Sg1,4);bad+=GetRSP!=rsp;
  s+=CallStkGrow(thr,0x10000,&Sg2,5,6);bad+=GetRSP!=rsp;
  s+=CallStkGrow(thr,0x10000,&Sg3,1,2,3);bad+=GetRSP!=rsp;
  return s*10+bad;
}
U0 SgAbi()
{
  I64 reg RSI k=12345;
  I64 caught=0,rsp=GetRSP;
  try CallStkGrow(0,0x10000,&SgThrow,1);
  catch {caught++;Fs->catch_except=TRUE;}
  "stkabi:%d %d %d %d %d %d\n",SgSum(0),SgSum(0x7FFFFFFF),k,caught,GetRSP==rsp,
	HashFind("CallStkGrow",Fs->hash_table,HTT_FUN)(CHashFun *)->exe_addr==&CallStkGrow;
}
SgAbi;
//A grown stack is at least the original's: the whole block TaskStkNew got, 33555392
//bytes for this request on 5.03 (KTask.HC:104).
I64 SgSpan(I64 n) {return n+(Fs->stk->stk_size>=33555392);}
"stkspan:%d\n",CallStkGrow(0x1000800,0x1000800,&SgSpan,0);
//UEFI port: CallStkGrow's grow path with no arguments, many times, at both stack parities.
//The thunk removes five slots; with too few copied, the saved RBP lay above RSP and a timer
//interrupt there corrupted it (PR #168).
I64 SgSlow0(I64 n)
{
  I64 i,bad=0;
  for (i=0;i<n;i++)
    bad+=CallStkGrow(0x7FFFFFFF,0x1000,&Sg0)!=7;
  return bad;
}
I64 SgSlow0Odd(I64 n,I64) {return SgSlow0(n);}
"slow0:%d %d\n",SgSlow0(20000),SgSlow0Odd(20000,0);
//UEFI port: an exception that compiler output throws (here a key device's PutS while LIST
//prints) reaches the caller of Cmp and ExeFile once, and they leak nothing they own.
I64 ko_armed=0;
Bool KoPutS(U8 *) {if (ko_armed) {ko_armed=0;throw('KeyOut');} return FALSE;}
CKeyDevEntry *ko_dev=KeyDevAdd(NULL,&KoPutS,0x10000000);
U8 *ko_src="asm {LIST NOP}\n";
FileWrite("KoLst.HC",ko_src,StrLen(ko_src));
I64 KoRun(I64 n)
{
  I64 i,caught=0;
  for (i=0;i<n;i++) {
    ko_armed=1;
    try Cmp("KoLst.HC");
    catch {caught+=Fs->except_ch=='KeyOut';Fs->catch_except=TRUE;}
    ko_armed=1;
    try ExeFile("KoLst.HC");
    catch {caught+=Fs->except_ch=='KeyOut';Fs->catch_except=TRUE;}
    ko_armed=1;
    try ExeFile("KoLst.HC",CCF_JUST_LOAD);
    catch {caught+=Fs->except_ch=='KeyOut';Fs->catch_except=TRUE;}
  }
  ko_armed=0;
  return caught;
}
I64 KoUsed() {return adam_task->data_heap->used_u8s+adam_task->code_heap->used_u8s;}
I64 KoLeak()
{
  I64 before,caught;
  KoRun(1);
  before=KoUsed;
  caught=KoRun(10);
  return caught*1000+(KoUsed-before);
}
"keyout:%d\n",KoLeak;
//ExeCmdLine passes the output's exception on as it is: KeyOut, not Compiler, no error count.
I64 KoCmd()
{
  CCmpCtrl *cc=CmpCtrlNew(StrNew("asm {LIST NOP}\n"));
  I64 ch=0,errs;
  ko_armed=1;
  try {Lex(cc);ExeCmdLine(cc);}
  catch {ch=Fs->except_ch;Fs->catch_except=TRUE;}
  ko_armed=0;
  errs=cc->error_cnt;
  CmpCtrlDel(cc);
  return (ch=='KeyOut')*10+errs;
}
"kocmd:%d\n",KoCmd;
QueRem(ko_dev);
Free(ko_dev);
"silent:%d ",IsSilent;
Bool old_s=Silent(ON);
"hidden";
I64 s2=IsSilent;
Silent(old_s);
"%d\n",s2;
CCmpCtrl *cc=CmpCtrlNew("2+3*4;1.5*2",CCF_DONT_FREE_BUF);
Lex(cc);
I64 type;
U8 *mc=LexExpression2Bin(cc,&type);
"bin:%d %d\n",Call(mc),type==RT_F64;
Free(mc);
Lex(cc);
mc=LexExpression2Bin(cc,&type);
"binf:%.1f %d\n",Call(mc)(F64),type==RT_F64;
Free(mc);
CmpCtrlDel(cc);
I64 hits=0;
interrupt U0 IntHit()
{
  hits++;
}
asm {
_FIRE::
	INT	I_USER
	RET
}
_extern _FIRE U0 Fire();
U8 *old_irq=IntEntrySet(I_USER,&IntHit,IDTET_TRAP);
Fire;Fire;Fire;
IntEntrySet(I_USER,old_irq,IDTET_IRQ);
"int:%d\n",hits;
//Step 5.4: the line table holds the first code of each statement, by line from the
//header; SrcLineNum gives each line back.
I64 LtFun(I64 n)
{
  I64 i,
      s=0;
  for (i=0;i<n;i++)
    s+=i;
  if (s>10) {
    s=s*2;
  } else
    s--;
  return s;
}
CHashFun *lt_f=HashFind("LtFun",Fs->hash_table,HTT_FUN);
CDbgInfo *lt=lt_f->dbg_info;
I64 lt_i,lt_n=lt->max_line+1-lt->min_line;
"lines:";
for (lt_i=0;lt_i<lt_n;lt_i++)
  if (lt->body[lt_i] && SrcLineNum(lt->body[lt_i])==lt->min_line+lt_i)
    " %d",lt_i;
"\nltrange:%d %d\n",lt->body[0]==lt_f->exe_addr,lt->body[lt_n]>lt->body[0];
//UEFI port (G9): D, Da with a count that wraps, and BptS throw 'BadAddr' for memory the
//kernel would fault on in Rust code; the original faults and enters the debugger.
I64 bad_n=0;
try D(0x7FFF00000000,16);
catch {bad_n+=Fs->except_ch=='BadAddr';Fs->catch_except=TRUE;}
try Da(0x1000,0x2000000000000000);
catch {bad_n+=Fs->except_ch=='BadAddr';Fs->catch_except=TRUE;}
try BptS(0x7FFF00000000);
catch {bad_n+=Fs->except_ch=='BadAddr';Fs->catch_except=TRUE;}
"badaddr:%d\n",bad_n;
