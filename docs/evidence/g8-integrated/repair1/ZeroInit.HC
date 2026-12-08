// Issue 13 F2 probe: explicit and nonconstant zero-size initializers on 5.03.
// Each case compiles through ExePrint; a compile error prints its ERROR line and throws.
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
Case("g0list","I64 zg0[0]={1,2,3,4,5,6,7,8,9,10};");
Case("g0listsz","sizeof(zg0);");
Case("g0empty","I64 zg1[0]={};");
Case("g0emptysz","sizeof(zg1);");
Case("g0str","U8 zg2[0]=\"longer than the eight byte minimum\";");
Case("g0strsz","sizeof(zg2);");
Case("g2x0","I64 zg3[2][0]={{1,2},{3,4}};");
Case("g2x0sz","sizeof(zg3);");
Case("g2x0empty","I64 zg4[2][0]={{},{}};");
Case("g2x0emptysz","sizeof(zg4);");
Case("g0x2","I64 zg5[0][2]={{1,2}};");
Case("g0x2sz","sizeof(zg5);");
Case("g2x0str","U8 zg6[2][0]={\"ab\",\"cd\"};");
Case("g2x0strsz","sizeof(zg6);");
Case("nzero","I64 zn=0;");
Case("gnlist","I64 zg7[zn]={1,2};");
Case("gnlistsz","sizeof(zg7);");
Case("gnempty","I64 zg8[zn]={};");
Case("gnemptysz","sizeof(zg8);");
Case("s0list","I64 ZS0() {static I64 s[0]={1,2}; return sizeof(s);}");
Case("s0listrun","ZS0;");
Case("s0empty","I64 ZS1() {static I64 s[0]={}; return sizeof(s);}");
Case("s0emptyrun","ZS1;");
Case("s0str","I64 ZS2() {static U8 s[0]=\"abc\"; return sizeof(s);}");
Case("s0strrun","ZS2;");
Case("l0list","I64 ZL0() {I64 l[0]={1,2}; return sizeof(l);}");
Case("l0empty","I64 ZL1() {I64 l[0]={}; return sizeof(l);}");
Case("l0emptyrun","ZL1;");
Case("l0str","I64 ZL2() {U8 l[0]=\"abc\"; return sizeof(l);}");
Case("lunsizedempty","I64 ZL3() {I64 b[]={}; return sizeof(b);}");
Case("lunsizedemptyrun","ZL3;");
Case("ctrl","I64 zc[2]={7,8};");
Case("ctrlval","zc[0]+zc[1]*10+sizeof(zc)*100;");
"probe done\n";
