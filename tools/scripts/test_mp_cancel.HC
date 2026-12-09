//Cancellation of a task inside a compiler operation (#20), with KERNEL_FAULT=cmp_pause:
//an include of Pause.HC holds the compiler lock for two seconds. Run by test_mp_faults.py
//as TOS_TEST_HC under -smp 4.
I64 a_in,b_in;

U0 Hold(I64 *flag)
{
  *flag=1;
  ExeFile("/Tmp/Pause.HC");
  *flag=2;
  while (TRUE)
    Yield;
}

I64 Sum(I64 x)
{
  return ExePrint("%d+3;",x)+Gs->num*100;
}

U0 Main()
{
  CTask *a,*b;
  I64 t0,dt;
  CJob *j1,*j2;
  //A holds the compiler on core 1; B waits for it on core 2.
  a=Spawn(&Hold,&a_in,"HoldA",1);
  while (!a_in)
    Yield;
  Sleep(300);
  b=Spawn(&Hold,&b_in,"HoldB",2);
  while (!b_in)
    Yield;
  Sleep(100);
  //The kill of A, from core 0, waits until A leaves the compiler.
  t0=cnts.jiffies;
  Kill(a,TRUE);
  dt=cnts.jiffies-t0;
  "cancel: a waited %d gone %d\n",dt>=1200,!TaskValidate(a);
  //B took the compiler when A gave it up; its kill is its own and waits for B too.
  t0=cnts.jiffies;
  Kill(b,TRUE);
  dt=cnts.jiffies-t0;
  "cancel: b waited %d gone %d\n",dt>=1200,!TaskValidate(b);
  //Both cores compile afterwards.
  "cancel: core0 %d\n",ExePrint("2+3;");
  j1=JobQue(&Sum,1,1,0);
  j2=JobQue(&Sum,2,2,0);
  "cancel: core1 %d core2 %d\n",JobResGet(j1),JobResGet(j2);
}

Main;
