//Prints what ScanCode2Char, Char2ScanCode and KbdBuildSC of Kernel/SerialDev/Keyboard.HC
//return on the original, as "name(args)=result" lines in hex. The output is kept in
//klib/tests/ref/Kbd.txt and recomputed by the tests of klib/src/kbd.rs.
//KbdBuildSC is fed bytes as the keyboard sends them. No letter is typed with CTRL and ALT
//both down, because that would call the handlers of <CTRL-ALT-letter>.
//The kernel exports KbdBuildSC, but no header declares it.
extern U0 KbdBuildSC(U8 raw_byte,Bool in_irq,U8 *_last_raw_byte,I64 *_last_sc);
I64 i,j,last_sc=0;
U8 last_raw=0;
I64 flags[6]={0,SCF_SHIFT,SCF_CTRL,SCF_CAPS,SCF_SHIFT|SCF_CAPS,SCF_E0_PREFIX};
U8 kb_raw[63]={
  0x1E,0x9E,0x2A,0x1E,0x9E,0x2A,0xAA,0x36,0xB6,		//a, shift a, shift repeats, right shift
  0x3A,0xBA,0x1E,0x9E,0x3A,0xBA,			//caps lock on, a, off
  0xE0,0x48,0xE0,0xC8,					//cursor up
  0x45,0xC5,0x47,0xC7,0xE0,0x47,0xE0,0xC7,0x53,0xD3,	//num lock on: keypad 7, home, keypad .
  0x45,0xC5,0x47,0xC7,					//num lock off: keypad 7
  0x1D,0x38,0x02,0x82,0xB8,0x9D,			//ctrl alt 1
  0xE0,0x1D,0xE0,0x9D,0xE0,0x38,0xE0,0xB8,		//right ctrl, right alt
  0x53,0xD3,0x52,0xD2,0xE0,0x53,0xE0,0xD3,		//keypad del and ins, delete
  0x46,0xC6,0xE0,0x5C,0xE0,0xDC,0x57,0xD7};		//scroll lock, the GUI key, F11
for (j=0;j<6;j++)
  for (i=0;i<0x60;i++)
    "ScanCode2Char(%X)=%X\n",i|flags[j],ScanCode2Char(i|flags[j]);
for (j=0;j<5;j++)
  for (i=0;i<128;i++)
    "Char2ScanCode(%X,%X)=%X\n",i,flags[j],Char2ScanCode(i,flags[j]);
for (i=0;i<63;i++) {
  KbdBuildSC(kb_raw[i],TRUE,&last_raw,&last_sc);
  "KbdBuildSC(%X)=%X\n",kb_raw[i],last_sc;
}
