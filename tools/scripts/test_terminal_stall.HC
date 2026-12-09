//G8 terminal stall fixture (issue #14, docs/G8-Terminal-Stall.md).
//test_terminal_stall.py lays it into the RAM disk as /Tmp/TermStall.HC and types
//#include "::/Tmp/TermStall.HC";TermStall(n); on the desktop. It runs the same calls
//the OS test suite makes around a new terminal (User with text, XTalk, PostMsg, then
//DeathWait's TaskWait and "Exit;"), but every wait has a deadline: User is spawned
//directly and its TaskWait bounded, and a terminal that will not exit is killed
//without waiting. A missed deadline
//prints the terminal's input filter ring and the jobs queued for each task of it, so a
//stall shows where the text or the keys stopped. Each line starts with "ts " and goes
//to the serial log through RawPrint and to the document.

I64 *ts_got=MAlloc(sizeof(I64)),ts_fail=0;
*ts_got=0;

U0 TsLog(U8 *fmt,...)
{
  U8 *st=StrPrintJoin(NULL,fmt,argc,argv);
  RawPrint(0,"%s",st);
  "%s",st;
  Free(st);
}

U0 TsJobs(U8 *who,CTask *t)
{//The task's filter links and up to 16 waiting jobs, copied with interrupts off.
  CJob *head,*j;
  I64 i,n=0,codes[16],msgs[16],a1s[16],a2s[16],flags,next,last,popup;
  if (!TaskValidate(t)) {
    TsLog("ts  %s %X invalid\n",who,t);
    return;
  }
  PUSHFD
  CLI
  flags=t->task_flags;
  next=t->next_input_filter_task;
  last=t->last_input_filter_task;
  popup=t->popup_task;
  head=&t->srv_ctrl.next_waiting;
  j=head->next;
  while (j!=head && n<16) {
    codes[n]=j->job_code;
    msgs[n]=j->msg_code;
    a1s[n]=j->aux1;
    a2s[n]=j->aux2;
    j=j->next;
    n++;
  }
  POPFD
  TsLog("ts  %s %X %s flags=%X next=%X last=%X popup=%X jobs=%d\n",
	who,t,t->task_name,flags,next,last,popup,n);
  for (i=0;i<n;i++)
    TsLog("ts   job code=%d msg=%d a1=%d a2=%X\n",codes[i],msgs[i],a1s[i],a2s[i]);
}

U0 TsDiag(U8 *stage,I64 cycle,CTask *t)
{
  ts_fail++;
  TsLog("ts stall %s cycle=%d got=%d focus=%X\n",stage,cycle,*ts_got,sys_focus_task);
  TsJobs("term",t);
  if (TaskValidate(t)) {
    if (t->next_input_filter_task!=t)
      TsJobs("next",t->next_input_filter_task);
    if (t->last_input_filter_task!=t &&
	  t->last_input_filter_task!=t->next_input_filter_task)
      TsJobs("last",t->last_input_filter_task);
    if (t->popup_task)
      TsJobs("popup",t->popup_task);
  }
}

Bool TsIdle(CTask *t,Bool cmd_line_pmt,I64 ms)
{//TaskWait(t,cmd_line_pmt) with a deadline.
  CTask *t1;
  CJob *head;
  while (ms>0) {
    if (!TaskValidate(t))
      return TRUE;
    t1=t->last_input_filter_task;
    if (t1==Fs || !TaskValidate(t1))
      return TRUE;
    head=&t1->srv_ctrl.next_waiting;
    if (head->next==head && Bt(&t1->task_flags,TASKf_IDLE) &&
	  (!cmd_line_pmt || Bt(&t1->task_flags,TASKf_CMD_LINE_PMT)))
      return TRUE;
    Sleep(10);
    ms-=10;
  }
  return FALSE;
}

Bool TsGot(I64 cycle,I64 ms)
{
  while (*ts_got!=cycle && ms>0) {
    Sleep(10);
    ms-=10;
  }
  return *ts_got==cycle;
}

U0 TsEnd(I64 cycle,CTask *t)
{//DeathWait(&t,TRUE) with deadlines.
  I64 ms=5000;
  if (!TsIdle(t,TRUE,5000))
    TsDiag("pmt",cycle,t);
  if (TaskValidate(t))
    XTalk(t,"Exit;\n");
  while (TaskValidate(t) && ms>0) {
    Sleep(10);
    ms-=10;
  }
  if (TaskValidate(t)) {
    TsDiag("exit",cycle,t);
    Kill(t,FALSE);
  }
}

CTask *TsUser(I64 cycle)
{//User without its text, with a deadline on its TaskWait (KTask.HC:424): the
//fixture holds the terminal before the wait, so a stall there is dumped too.
  CTask *t=Spawn(&UserCmdLine);
  if (!TsIdle(t,FALSE,5000))
    TsDiag("spawn",cycle,t);
  return t;
}

U0 TsCycle(I64 cycle)
{//Shape 0 is TSFile, 1 TSFileChar, 2 DoLightTable, 3 TSFileChar with a demo.
//User(text) is TsUser then XTalk(text), as the original User does.
  CTask *t=TsUser(cycle);
  I64 shape=cycle&3;
  U8 *st=MStrPrint("*(%d)(I64 *)=%d;",ts_got,cycle);
  switch (shape) {
    case 0:
      XTalk(t,"%s\n",st);
      break;
    case 1:
    case 3:
      XTalk(t,"%s\n",st);
      if (!TsIdle(t,FALSE,5000))
	TsDiag("xtalk",cycle,t);
      break;
    case 2:
      XTalk(t,"%s\n\n",st);
      if (!TsIdle(t,FALSE,5000))
	TsDiag("user",cycle,t);
      break;
  }
  if (!TsGot(cycle,5000))
    TsDiag("text",cycle,t);
  if (shape==3) {
    XTalk(t,"#include \"::/Demo/Graphics/Lines\";\n");
    if (!TsIdle(t,FALSE,5000))
      TsDiag("demo",cycle,t);
    Sleep(750);
  }
  if (shape) {
    PostMsg(t,MSG_KEY_DOWN_UP,CH_SPACE,0);
    if (!TsIdle(t,FALSE,5000))
      TsDiag("key",cycle,t);
  }
  TsEnd(cycle,t);
  Free(st);
}

U0 TsExeCycle(I64 cycle)
{//H2: a TaskExe job queued for a terminal at its prompt, then text behind it. The
//original ScanMsg runs the task's jobs before its messages (Message.HC:51), so the
//job stores -cycle and the text then stores cycle.
  CTask *t=TsUser(cycle);
  U8 *st=MStrPrint("*(%d)(I64 *)=%d;",ts_got,-cycle);
  if (!TsIdle(t,TRUE,5000))
    TsDiag("pmt",cycle,t);
  TaskExe(t,NULL,st,1<<JOBf_FREE_ON_COMPLETE);
  if (!TsGot(-cycle,5000))
    TsDiag("exejob",cycle,t);
  Free(st);
  st=MStrPrint("*(%d)(I64 *)=%d;",ts_got,cycle);
  XTalk(t,"%s\n",st);
  if (!TsGot(cycle,5000))
    TsDiag("text",cycle,t);
  TsEnd(cycle,t);
  Free(st);
}

U0 TermStallExe(I64 cycles=4)
{
  I64 i;
  TsLog("ts start exe cycles=%d\n",cycles);
  for (i=1;i<=cycles;i++)
    TsExeCycle(i);
  TsLog("ts end cycles=%d fails=%d\n",cycles,ts_fail);
}

U0 TsText(U8 *who,U8 *src,I64 max)
{//The last max bytes of src on one line: dollar signs as #, control bytes as |, so
//the doc prints them as text.
  U8 *st,*q;
  I64 n=StrLen(src);
  if (n>max) src+=n-max;
  st=StrNew(src);
  for (q=st;*q;q++)
    if (*q==36) //the dollar sign; written as a literal it starts a DolDoc command
      *q='#';
    else if (*q<CH_SPACE)
      *q='|';
  TsLog("ts  %s %s\n",who,st);
  Free(st);
}

U0 TsDoc(U8 *who,CTask *t)
{//The terminal's document: its cursor and the text at its end.
  CDoc *doc;
  CDocEntry *e;
  U8 *st;
  if (!TaskValidate(t) || !(doc=t->put_doc)) {
    TsLog("ts doc %s none\n",who);
    return;
  }
  e=doc->cur_entry;
  TsLog("ts doc %s flags=%X cur_col=%d cur_at_end=%d type=%d\n",who,
	doc->flags,doc->cur_col,e==doc,e->type_u8);
  if (e!=doc && e->de_flags&DOCEF_TAG && e->tag)
    TsText("cur",e->tag,80);
  st=DocSave(doc);
  TsText("end",st,1200);
  Free(st);
}

U0 TermBattle()
{//DoBattleLines of Misc/OSTestSuite.HC with deadlines, and the terminal's
//document dumped before and after DeathWait's Exit (issue #14).
  CTask *t=TsUser(1);
  I64 ms=5000;
  TsLog("ts start battle\n");
  XTalk(t,"#include \"::/Demo/Games/BattleLines\";\n");
  while (!TaskValidate(t->popup_task) && ms>0) {
    Sleep(10);
    ms-=10;
  }
  if (!TaskValidate(t->popup_task))
    TsDiag("popup",1,t);
  else {
    if (!TsIdle(t->popup_task,FALSE,5000))
      TsDiag("popupidle",1,t);
    PostMsg(t->popup_task,MSG_KEY_DOWN_UP,CH_SPACE,0);
    ms=5000;
    while (TaskValidate(t->popup_task) && ms>0) {
      Sleep(10);
      ms-=10;
    }
    if (TaskValidate(t->popup_task))
      TsDiag("popupend",1,t);
  }
  MsSet(430,300,,TRUE);
  InSetMs(10,530,400);
  MsSet(,,,FALSE);
  PostMsg(t,MSG_KEY_DOWN_UP,CH_SHIFT_ESC,0);
  if (!TsIdle(t,TRUE,5000))
    TsDiag("game",1,t);
  TsDoc("before",t);
  XTalk(t,"Exit;\n");
  ms=5000;
  while (TaskValidate(t) && ms>0) {
    Sleep(10);
    ms-=10;
  }
  if (TaskValidate(t)) {
    TsDoc("after",t);
    TsDiag("exit",1,t);
    Kill(t,FALSE);
  }
  TsLog("ts end cycles=1 fails=%d\n",ts_fail);
}

Bool TsPost(CTask *t,I64 code,I64 a1,I64 a2,U8 *stage)
{//PostMsgWait with a deadline.
  PostMsg(t,code,a1,a2);
  if (TsIdle(t,FALSE,5000))
    return TRUE;
  TsDiag(stage,1,t);
  return FALSE;
}

//The clicks of DoLightTable; 5.03 refuses initialised local arrays.
I64 ts_xs[11]={100,100,100,120,160,320,480,520,540,540,540},
    ts_ys[11]={200,200,200,180,120,10,120,180,200,200,200};

U0 TermLight()
{//DoLightTable of Misc/OSTestSuite.HC:658 with deadlines and a mark per step.
  CTask *t=TsUser(1);
  I64 i;
  TsLog("ts start light\n");
  XTalk(t,"#include \"::/Demo/Graphics/LightTable\";\n\n");
  if (!TsIdle(t,FALSE,10000))
    TsDiag("light",1,t);
  TsLog("ts mark started\n");
  if (TsPost(t,MSG_KEY_DOWN_UP,'2',0,"key2") &&
	TsPost(t,MSG_MS_L_DOWN,100,200,"ldown") &&
	TsPost(t,MSG_MS_L_UP,640-100,200,"lup")) {
    TsLog("ts mark line\n");
    TsPost(t,MSG_KEY_DOWN_UP,'3',0,"key3");
    for (i=0;i<11;i++)
      if (!TsPost(t,MSG_MS_L_DOWN_UP,ts_xs[i],ts_ys[i],"click"))
	break;
    TsPost(t,MSG_MS_R_DOWN_UP,0,0,"rclick");
    TsLog("ts mark spline\n");
    TsPost(t,MSG_KEY_DOWN_UP,'4',0,"key4"); //OSTestSuite.HC:680-688
    TsPost(t,MSG_MS_L_DOWN_UP,320,190,"fill");
    TsLog("ts mark fill\n");
    TsPost(t,MSG_KEY_DOWN_UP,'5',0,"key5");
    TsPost(t,MSG_MS_L_DOWN,460,280,"raydown");
    TsPost(t,MSG_MS_L_UP,500,220,"rayup");
    TsLog("ts mark ray\n");
    Sleep(1500);
    TsPost(t,MSG_KEY_DOWN_UP,CH_ESC,0,"esc");
    TsLog("ts mark esc\n");
  }
  TsEnd(1,t);
  TsLog("ts end cycles=1 fails=%d\n",ts_fail);
}

U0 TermRev()
{//The loop of Demo/RevFileDemo/Rev.HC with a cap, run in this task: the
//line count must fall by one per pass. Then the suite's DoRevFile.
  CDoc *doc_in=DocRead("::/Demo/RevFileDemo/DemoPoemBwd.DD.Z"),
	*doc_out=DocNew("~/TsRev.DD.Z");
  CDocEntry *e;
  CTask *t;
  I64 i=0,n0=QueCnt(doc_in),sel,cur_y;
  TsLog("ts start rev entries=%d\n",n0);
  DocTop(doc_in);
  while (doc_in->head.next!=doc_in && i<1000) {
    EdLineDown(doc_in,SC_CURSOR_DOWN|SCF_SHIFT);
    sel=0; //entries EdLineDown selected, which ClipCut moves to the clip
    for (e=doc_in->head.next;e!=doc_in;e=e->next)
      if (e->type&DOCET_SEL) sel++;
    cur_y=doc_in->cur_entry->y;
    ClipCut(doc_in);
    DocTop(doc_out);
    ClipPaste(doc_out);
    if (i<5 || !(i%50))
      TsLog("ts mark pass=%d in=%d out=%d sel=%d clip=%d cur_y=%d\n",i,
	    QueCnt(doc_in),QueCnt(doc_out),sel,QueCnt(sys_clip_doc),cur_y);
    i++;
  }
  if (doc_in->head.next!=doc_in)
    TsDiag("revloop",i,Fs);
  TsLog("ts mark loop passes=%d\n",i);
  DocDel(doc_in);
  DocDel(doc_out);
  //Then DoRevFile itself (Misc/OSTestSuite.HC:1336), with deadlines.
  Del("~/DemoPoemFwd.DD*");
  t=TsUser(1);
  XTalk(t,"#include \"::/Demo/RevFileDemo/Rev\";"
	"Type(\"~/DemoPoemFwd.DD.Z\");Sleep(750);\n");
  TsEnd(1,t);
  TsLog("ts end cycles=1 fails=%d\n",ts_fail);
}

U0 TermStall(I64 cycles=40)
{
  I64 i;
  TsLog("ts start cycles=%d\n",cycles);
  for (i=1;i<=cycles;i++)
    TsCycle(i);
  TsLog("ts end cycles=%d fails=%d\n",cycles,ts_fail);
}

Bool TsDeath(CTask *t,I64 ms)
{//The loop of DeathWait (KTask.HC:44) with a deadline.
  while (TaskValidate(t) && ms>0) {
    Sleep(10);
    ms-=10;
  }
  return !TaskValidate(t);
}

U0 TermBattleSuite(I64 cycles=10)
{//DoBattleLines of Misc/OSTestSuite.HC:777 step for step, with the second the suite
//runner's TsShot waits before each DeathWait (tos_suite.py with_shots). Every wait has a
//five-second deadline; a missed one dumps, kills the terminal and goes on (issue #177).
  CTask *t;
  I64 i,ms;
  TsLog("ts start battlesuite cycles=%d\n",cycles);
  for (i=1;i<=cycles;i++) {
    t=TsUser(i);
    XTalk(t,"#include \"::/Demo/Games/BattleLines\";\n");
    ms=5000; //BirthWait
    while (!TaskValidate(t->popup_task) && ms>0) {
      Sleep(10);
      ms-=10;
    }
    if (!TaskValidate(t->popup_task)) {
      TsDiag("popup",i,t);
      goto bs_kill;
    }
    if (!TsIdle(t->popup_task,FALSE,5000)) { //TaskWait
      TsDiag("popupidle",i,t);
      goto bs_kill;
    }
    PostMsg(t->popup_task,MSG_KEY_DOWN_UP,CH_SPACE,0); //PostMsgWait
    if (!TsIdle(t->popup_task,FALSE,5000)) {
      TsDiag("popupkey",i,t);
      goto bs_kill;
    }
    Sleep(1000);
    if (!TsDeath(t->popup_task,5000)) { //DeathWait
      TsDiag("popupend",i,t);
      goto bs_kill;
    }
    MsSet(430,300,,TRUE);
    InSetMs(10,530,400);
    MsSet(,,,FALSE);
    PostMsg(t,MSG_KEY_DOWN_UP,CH_SHIFT_ESC,0); //PostMsgWait
    if (!TsIdle(t,FALSE,5000)) {
      TsDiag("shiftesc",i,t);
      goto bs_kill;
    }
    Sleep(1000);
    if (!TsIdle(t,TRUE,5000)) {
      TsDiag("game",i,t);
      goto bs_kill;
    }
    TsDoc("before",t);
    XTalk(t,"Exit;\n");
    if (TsDeath(t,5000))
      goto bs_next;
    TsDoc("after",t);
    TsDiag("exit",i,t);
bs_kill: //every stall: kill the terminal and its pop-up, then the next cycle
    if (TaskValidate(t) && TaskValidate(t->popup_task))
      Kill(t->popup_task,FALSE);
    Kill(t,FALSE);
    TsDeath(t,5000);
bs_next:
  }
  TsLog("ts end cycles=%d fails=%d\n",cycles,ts_fail);
}
