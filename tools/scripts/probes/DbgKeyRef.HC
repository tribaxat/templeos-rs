// One controlled FIFO ordering per fresh VM. See test_debugkey.py --fifo.
// Dbg uses the real Dbg2/GetS/GetKey path; real IRQ delivery is tested separately.
extern U0 KbdHndlr();
#ifndef DBGKEY_NAME
#define DBGKEY_NAME "pending"
#define DBGKEY_DECODED 0
#define DBGKEY_REPEAT FALSE
#endif

I64 g8_first_d=-1,g8_next_calls=0;
U8 g8_chord[3]={0x1D,0x38,0x20}; // Ctrl down, Alt down, d down.
U0 G8Next() {g8_first_d=0; g8_next_calls++;}
U0 dG8Next() {g8_first_d=1; g8_next_calls++;}

U0 G8Byte(U8 b)
{
  if (!FifoU8Ins(kbd.fifo2,b))
    throw('G8Fifo');
}

U0 G8Type(U8 *st)
{
  I64 ch,sc;
  while (ch=*st++) {
    sc=Char2ScanCode(ch);
    if (!sc || sc & ~(0x7F|SCF_SHIFT))
      throw('G8Key');
    if (sc & SCF_SHIFT) G8Byte(0x2A);
    G8Byte(sc & 0x7F);
    G8Byte((sc & 0x7F)|0x80);
    if (sc & SCF_SHIFT) G8Byte(0xAA);
  }
}

U0 G8Case(U8 *name,I64 decoded,Bool repeat=FALSE)
{
  CKbdStateGlbls saved;
  CFifoU8 *prefix=FifoU8New(8),*raw=FifoU8New(0x1000);
  CFifoI64 *sc_fifo=FifoI64New(0x1000);
  I64 i,before_sc,after_sc,preexisting,remaining;
  CTask *old_focus=sys_focus_task;

  PUSHFD
  CLI
  MemCpy(&saved,&kbd,sizeof(CKbdStateGlbls));
  kbd.fifo=prefix;
  kbd.fifo2=raw;
  kbd.scan_code_fifo=sc_fifo;
  kbd.scan_code=0;
  kbd.rst=FALSE;
  // KbdHndlr's private last_raw_byte is not in saved: force a known non-E0 state.
  G8Byte(0x9D);
  KbdHndlr;
  FifoI64Flush(sc_fifo);
  kbd.scan_code=0;
  preexisting=FlushMsgs;
  // Task-level decoding suppresses Ctrl-Alt-d without calling its IRQ-only hook.
  for (i=0;i<3;i++) {
    G8Byte(g8_chord[i]);
    if (i<decoded) KbdHndlr;
  }
  if (repeat) G8Byte(0x20);
  G8Byte(0xA0); // d up: must remain MSG_KEY_UP, never a second character.
  G8Byte(0xB8); // Alt up.
  G8Byte(0x9D); // Ctrl up.
  // The first line becomes G8Next; or dG8Next;. Both are valid and record which.
  G8Type("G8Next;\nG2;\n");
  before_sc=kbd.scan_code;
  g8_first_d=-1;
  g8_next_calls=0;
  Dbg;
  after_sc=kbd.scan_code;
  remaining=FlushMsgs; // Do not let synthetic key-up messages survive the fixture.
  MemCpy(&kbd,&saved,sizeof(CKbdStateGlbls));
  sys_focus_task=old_focus;
  POPFD

  FifoU8Del(prefix);
  FifoU8Del(raw);
  FifoI64Del(sc_fifo);
  "ref dbgkey.%s.before_sc=%X\n",name,before_sc;
  "ref dbgkey.%s.after_sc=%X\n",name,after_sc;
  "ref dbgkey.%s.preexisting_msgs=%d\n",name,preexisting;
  "ref dbgkey.%s.remaining_msgs=%d\n",name,remaining;
  "ref dbgkey.%s.first_d=%d\n",name,g8_first_d;
  "ref dbgkey.%s.next_calls=%d\n",name,g8_next_calls;
  "ref dbgkey.%s.returned=1\n",name;
  if (g8_next_calls!=1 || g8_first_d<0)
    throw('G8Input');
}

// Avoid Dbg2's mouse-install Yield loop while our FIFO fixture is installed.
while (!ms_hard.install_attempts) Sleep(10);
"ref dbgkey.entry=explicit-dbg-with-queued-scancodes\n";
G8Case(DBGKEY_NAME,DBGKEY_DECODED,DBGKEY_REPEAT);
"ref dbgkey.complete=1\n";
