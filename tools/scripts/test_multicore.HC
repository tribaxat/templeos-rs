//Runs each program of Demo/MultiCore in a terminal of its own, as OSTestSuite.HC does, and
//prints that terminal's document between "mc: begin" and "mc: end" lines, on screen and
//through RawPrint, which the Rust kernel copies to its serial log. test_multicore.py runs
//it on the original and on the Rust kernel with the same -smp and compares the two.

U0 Out(U8 *st)
{
  "%s",st;
  RawPrint(0,"%s",st);
}

U0 Cap(U8 *name,CTask *task)
{
  I64 size;
  U8 *buf=DocSave(task->put_doc,&size),*st=MStrPrint("\nmc: begin %s\n",name);
  Out(st);
  Out(buf);
  Out("\nmc: end\n");
  Free(st);
  Free(buf);
}

//Waiting for the terminal to be idle is not enough: JobResGet and Sleep set TASKf_IDLE.
//The command ends by setting a flag the driver waits for, at most two minutes.
U0 Run(U8 *name,U8 *cmd,I64 keys=0,I64 ms=750)
{
  I64 done=FALSE,t0=cnts.jiffies;
  CTask *task=User;
  XTalk(task,"%s;*(%d)(I64 *)=TRUE;\n",cmd,&done);
  while (keys--) {
    Sleep(ms);
    PostMsgWait(task,MSG_KEY_DOWN_UP,CH_SPACE,0);
  }
  while (!done && cnts.jiffies-t0<120000)
    Sleep(100);
  Cap(name,task);
  Kill(task);
}

U0 Demo(U8 *name,I64 keys=0,I64 ms=750)
{
  U8 *st=MStrPrint("#include \"::/Demo/MultiCore/%s\";Sleep(750)",name);
  Run(name,st,keys,ms);
  Free(st);
}

U0 Main()
{
  U8 *st=MStrPrint("mc: cores %d\n",mp_cnt);
  Out(st);
  Free(st);
  Demo("Lock");
  Demo("Primes");
  Demo("MPAdd",2);
  if (FileFind(BIBLE_FILENAME))
    Demo("Palindrome");
  if (mp_cnt>1) {
    Demo("MPRadix");
    Demo("MPPrint");
    Demo("Interrupts");
    Demo("LoadTest",1,10000);
    Run("CPURep","CPURep(TRUE);Sleep(750)");
  }
  Out("mc: done\n");
}

Main;
