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
