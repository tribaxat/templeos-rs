// Issue #161: task-level Ctrl-Alt callbacks inside the debugger's keyboard poll.
// Seeds set-1 bytes into a private kbd.fifo2, then enters Dbg; GetKey polls that FIFO
// with interrupts off (Message.HC:159). Ctrl-Alt-L runs a task-level callback that
// records its context, spawns a worker and waits a bounded number of Yields for it.
// Ctrl-Alt-K runs a task-level callback that throws. Runs the same on the original
// (tos_ref.py run) and the port (TOS_TEST_HC with run_kernel.py).

I64 ca_calls=0,ca_if=-1,ca_dbg=-1,ca_single=-1,ca_seen_in_cb=-1,ca_worker=0,
    ca_after_cmds=0,ca_throws=0,ca_cmd_if=-1;

U0 CAWorker(I64) {ca_worker++;}

U0 CtrlAltProbeL(I64)
{
  I64 i;
  ca_calls++;
  ca_if=GetRFlags>>9&1;
  ca_dbg=IsDbgMode;
  ca_single=IsSingleUser;
  Spawn(&CAWorker,NULL,"CAWorker");
  for (i=0;i<100 && !ca_worker;i++)
    Yield;
  ca_seen_in_cb=ca_worker;
}

U0 CtrlAltProbeK(I64)
{
  ca_throws++;
  throw('CAProbe');
}

U0 CANext() {ca_after_cmds++; ca_cmd_if=GetRFlags>>9&1;}

U0 CAByte(U8 b)
{
  if (!FifoU8Ins(kbd.fifo2,b))
    throw('CAFifo');
}

U0 CAType(U8 *st)
{
  I64 ch,sc;
  while (ch=*st++) {
    sc=Char2ScanCode(ch);
    if (!sc || sc & ~(0x7F|SCF_SHIFT))
      throw('CAKey');
    if (sc & SCF_SHIFT) CAByte(0x2A);
    CAByte(sc & 0x7F);
    CAByte((sc & 0x7F)|0x80);
    if (sc & SCF_SHIFT) CAByte(0xAA);
  }
}

U0 CAChord(U8 make)
{
  CAByte(0x1D); CAByte(0x38); CAByte(make);
  CAByte(make|0x80); CAByte(0xB8); CAByte(0x9D);
}

U0 CACase()
{
  CKbdStateGlbls saved;
  CFifoU8 *prefix=FifoU8New(8),*raw=FifoU8New(0x1000);
  CFifoI64 *sc_fifo=FifoI64New(0x1000);
  I64 i,caught=0,if_after=-1,remaining;
  CTask *old_focus=sys_focus_task;

  CtrlAltCBSet('L',&CtrlAltProbeL,"Probe L");
  CtrlAltCBSet('K',&CtrlAltProbeK,"Probe K");
  PUSHFD
  CLI
  MemCpy(&saved,&kbd,sizeof(CKbdStateGlbls));
  kbd.fifo=prefix;
  kbd.fifo2=raw;
  kbd.scan_code_fifo=sc_fifo;
  kbd.scan_code=0;
  kbd.rst=FALSE;
  FlushMsgs;
  CAByte(0x9D); // Neutral Ctrl up: a non-E0 byte for the private decoder state.
  CAChord(0x26); // Ctrl-Alt-L
  CAType("CANext;\n");
  CAChord(0x25); // Ctrl-Alt-K
  CAType("CANext;\nG2;\n");
  try
    Dbg;
  catch {
    caught=Fs->except_ch;
    Fs->catch_except=TRUE;
  }
  if_after=GetRFlags>>9&1;
  remaining=FlushMsgs;
  MemCpy(&kbd,&saved,sizeof(CKbdStateGlbls));
  sys_focus_task=old_focus;
  POPFD
  for (i=0;i<200 && !ca_worker;i++)
    Sleep(5);
  CtrlAltCBSet('L',NULL);
  CtrlAltCBSet('K',NULL);
  FifoU8Del(prefix);
  FifoU8Del(raw);
  FifoI64Del(sc_fifo);
  "ref dbgca.cb_calls=%d\n",ca_calls;
  "ref dbgca.cb_if=%d\n",ca_if;
  "ref dbgca.cb_dbg_mode=%d\n",ca_dbg;
  "ref dbgca.cb_single_user=%d\n",ca_single;
  "ref dbgca.worker_seen_in_cb=%d\n",ca_seen_in_cb;
  "ref dbgca.worker_after_return=%d\n",ca_worker;
  "ref dbgca.throws=%d\n",ca_throws;
  "ref dbgca.cmds=%d\n",ca_after_cmds;
  "ref dbgca.cmd_if=%d\n",ca_cmd_if;
  "ref dbgca.caught=%X\n",caught;
  "ref dbgca.if_after_dbg=%d\n",if_after;
  "ref dbgca.remaining_msgs=%d\n",remaining;
  "ref dbgca.if_restored=%d\n",GetRFlags>>9&1;
}

// Avoid Dbg2's mouse-install Yield loop while the FIFO fixture is installed.
while (!ms_hard.install_attempts) Sleep(10);
CACase;
"ref dbgca.complete=1\n";
