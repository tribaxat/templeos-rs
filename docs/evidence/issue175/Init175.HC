// Issue 175 probe: [] initialiser diagnostics and local array initialisers on 5.03.
// Each case compiles through ExePrint; a compile error prints its ERROR line and throws.
// Every local store lands in a I64 noreg guard declared first, never in the saved RBP.
U0 Case(U8 *name,U8 *src)
{
  I64 r;
  try {
    r=ExePrint("%s",src);
    "%s ok %d\n",name,r;
  } catch {
    "%s threw %c\n",name,Fs->except_ch;
    Fs->catch_except=TRUE;
  }
}
Case("glist","I64 ga[]={1,2};");
Case("gclass","class CA {I64 x;}; CA gc[]={{1},{2}};");
Case("slist","I64 SA() {static I64 s[]={1,2}; return 0;}");
Case("mlist","class CM {I64 a[]={1,2};};");
Case("mnone","class CN {I64 a[]; I64 b;}; sizeof(CN);");
Case("margs","U0 FA(I64 a[]={1}) {}");
Case("margnone","U0 FB(I64 a[]) {}");
Case("lstr","I64 LS() {U8 l[]=\"abc\"; return 0;}");
Case("llist","I64 LL() {I64 l[]={1,2}; return 0;}");
Case("lempty","I64 LE() {I64 b[]={}; return 0;}");
Case("l0int","I64 L0() {I64 noreg g=0x1100; U8 l[0]=0x22; return g;}");
Case("l0intrun","L0;");
Case("l0str","I64 L1() {I64 noreg g=-1; U8 l[0]=\"abc\"; return g!=-1;}");
Case("l0strrun","L1;");
Case("l4str","I64 L2() {I64 noreg g=-1; U8 l[4]=\"abc\"; return g!=-1;}");
Case("l4strrun","L2;");
Case("l4int","I64 L3() {I64 noreg g=0x1100; U8 l[4]=0x33; return g;}");
Case("l4intrun","L3;");
Case("l23int","I64 L4() {I64 noreg g=0x1100; U8 l[2][3]=0x44; return g;}");
Case("l23intrun","L4;");
"probe done\n";
