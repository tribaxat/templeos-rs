//Multicore jobs (#20): JobQue to every core, Spawn on a core, Kill of Seth tasks,
//a throwing job, ticks on every core and lock{} across cores. Runs as TOS_TEST_HC
//on the Rust kernel and with tos_ref.py on the original, with the same -smp; prints
//no addresses or times.
I64 JobNum(I64 x)
{
  return x*100+Gs->num;
}

I64 JobThrow(I64)
{
  throw('JobThrow');
  return 5;
}

I64 JobSleep(I64)
{
  I64 j=cnts.jiffies;
  Sleep(100);
  return cnts.jiffies-j>=100;
}

#define CNT 0x100000
I64 glbl;

I64 JobLocked(I64)
{
  I64 i;
  for (i=0;i<CNT;i++)
    lock glbl++;
  return 0;
}

I64 spawned_core;
U0 SpawnedTask(I64)
{
  spawned_core=Gs->num;
  while (TRUE)
    Yield;
}

U0 Main()
{
  I64 i;
  CJob *jobs[MP_PROCESSORS_NUM];
  CTask *t;
  "mp: cnt=%d mp_run_level=%d\n",mp_cnt,Bt(&sys_run_level,RLf_MP);
  for (i=0;i<mp_cnt;i++)
    jobs[i]=JobQue(&JobNum,i+1,i,0);
  for (i=0;i<mp_cnt;i++)
    "mp: job %d=%d\n",i,JobResGet(jobs[i]);
  try {
    JobQue(&JobNum,1,mp_cnt,0);
    "mp: no throw\n";
  } catch {
    "mp: throw %c\n",Fs->except_ch;
    Fs->catch_except=TRUE;
  }
  for (i=1;i<mp_cnt;i++) {
    jobs[i]=JobQue(&JobThrow,NULL,i,0);
    "mp: throwing job %d=%d\n",i,JobResGet(jobs[i]);
  }
  for (i=0;i<mp_cnt;i++)
    "mp: kill seth %d=%d\n",i,Kill(cpu_structs[i].seth_task);
  for (i=1;i<mp_cnt;i++) {
    jobs[i]=JobQue(&JobSleep,NULL,i,0);
    "mp: sleep %d=%d\n",i,JobResGet(jobs[i]);
  }
  for (i=1;i<mp_cnt;i++) {
    spawned_core=-1;
    t=Spawn(&SpawnedTask,NULL,"Spawned",i);
    while (spawned_core<0)
      Yield;
    "mp: spawned on %d=%d gs=%d\n",i,spawned_core,t->gs==&cpu_structs[i];
    Kill(t);
  }
  glbl=0;
  for (i=0;i<mp_cnt;i++)
    jobs[i]=JobQue(&JobLocked,NULL,i,0);
  for (i=0;i<mp_cnt;i++)
    JobResGet(jobs[i]);
  "mp: locked %d\n",glbl==CNT*mp_cnt;
  for (i=1;i<mp_cnt;i++)
    "mp: ticks %d=%d\n",i,cpu_structs[i].total_jiffies>0;
  "mp: done\n";
}

Main;
