//Prints what StrScan, Str2I64, Str2F64 and Str2Date of Kernel/StrScan.HC return on the
//original, as "name(args)=result" lines. Str2DateDay lines depend on the clock, so run with:
//TOS_QEMU_ARGS="-rtc base=2023-12-15T12:00:00" py -I tools/scripts/tos_ref.py run tools/scripts/probes/ScanRef.HC
//The output is kept in klib/tests/ref/Scan.txt and recomputed by the tests of klib/src/scan.rs.
U0 RefI(U8 *st,I64 radix=10)
{
  U8 *e;
  I64 v=Str2I64(st,radix,&e);
  "Str2I64(\"%Q\",%d)=%d,%d\n",st,radix,v,e-st;
}

U0 RefF2(U8 *st,U8 *quoted)
{//quoted is st as %Q prints it; the infinity character is written as \xEC
  U8 *e;
  F64 d=Str2F64(st,&e);
  I64 *p=&d;
  "Str2F64(\"%s\")=%d,%d\n",quoted,*p,e-st;
}

U0 RefF(U8 *st)
{
  U8 *quoted=MStrPrint("%Q",st);
  RefF2(st,quoted);
  Free(quoted);
}

U0 RefDate(U8 *st)
{//A date that does not depend on the clock
  "Str2Date(\"%Q\")=%d\n",st,Str2Date(st);
}

U0 RefDay(U8 *st)
{//The day of a date that depends on the clock
  CDate c=Str2Date(st);
  "Str2DateDay(\"%Q\")=%d\n",st,c.date;
}

U0 ScanI(U8 *src,U8 *fmt,I64 n=3)
{//n addresses of I64
  I64 a=-99,b=-99,c=-99,r=-1;
  try {
    switch (n) {
      case 0: r=StrScan(src,fmt)-src; break;
      case 1: r=StrScan(src,fmt,&a)-src; break;
      case 2: r=StrScan(src,fmt,&a,&b)-src; break;
      case 3: r=StrScan(src,fmt,&a,&b,&c)-src; break;
    }
  } catch
    Fs->catch_except=TRUE;
  "ScanI(\"%Q\",\"%Q\",%d)=%d,%d,%d,%d\n",src,fmt,n,r,a,b,c;
}

U0 ScanL(U8 *src,U8 *fmt,I64 len)
{//A length for '*', then two addresses of I64
  I64 a=-99,b=-99,r=-1;
  try {
    r=StrScan(src,fmt,len,&a,&b)-src;
  } catch
    Fs->catch_except=TRUE;
  "ScanL(\"%Q\",\"%Q\",%d)=%d,%d,%d\n",src,fmt,len,r,a,b;
}

U0 ScanC(U8 *src,U8 *fmt)
{//Two addresses for characters
  I64 a=0x1111,b=0x1111,r=-1;
  try {
    r=StrScan(src,fmt,&a,&b)-src;
  } catch
    Fs->catch_except=TRUE;
  "ScanC(\"%Q\",\"%Q\")=%d,%d,%d\n",src,fmt,r,a,b;
}

U0 ScanF(U8 *src,U8 *fmt)
{//Two addresses of F64, printed as their bits
  F64 x=-1.0,y=-1.0;
  I64 r=-1,*p=&x,*q=&y;
  try {
    r=StrScan(src,fmt,&x,&y)-src;
  } catch
    Fs->catch_except=TRUE;
  "ScanF(\"%Q\",\"%Q\")=%d,%d,%d\n",src,fmt,r,*p,*q;
}

U0 ScanZ(U8 *src,U8 *fmt)
{//An address of I64 and a list
  I64 a=-99,r=-1;
  try {
    r=StrScan(src,fmt,&a,"zero\0one\0@uno\0two\0twelve\0")-src;
  } catch
    Fs->catch_except=TRUE;
  "ScanZ(\"%Q\",\"%Q\")=%d,%d\n",src,fmt,r,a;
}

U0 ScanDef(U8 *src,U8 *fmt)
{//An address of I64 and the name of a define
  I64 a=-99,r=-1;
  try {
    r=StrScan(src,fmt,&a,"ST_SCAN_REF")-src;
  } catch
    Fs->catch_except=TRUE;
  "ScanDef(\"%Q\",\"%Q\")=%d,%d\n",src,fmt,r,a;
}

U0 ScanS(U8 *src,U8 *fmt)
{//Two addresses of string pointers
  U8 b1[64],b2[64],*p1=b1,*p2=b2;
  I64 r=-1;
  StrCpy(b1,"?");
  StrCpy(b2,"?");
  try {
    r=StrScan(src,fmt,&p1,&p2)-src;
  } catch
    Fs->catch_except=TRUE;
  "ScanS(\"%Q\",\"%Q\")=%d,\"%Q\",\"%Q\"\n",src,fmt,r,b1,b2;
}

U0 RefScan()
{
  I64 i;
  RefI("");
  RefI("0");
  RefI("123");
  RefI("  \t\n-42xyz");
  RefI("+-+-7");
  RefI("--5");
  RefI("- 5");
  RefI("12 34");
  RefI("0x1F");
  RefI("0X1fg");
  RefI("0b1012");
  RefI("0d129a");
  RefI("0o17");
  RefI("017");
  RefI("0x");
  RefI("00x10");
  RefI("-0x10");
  RefI("0-5");
  RefI("9223372036854775807");
  RefI("9223372036854775808");
  RefI("-9223372036854775808");
  RefI("99999999999999999999");
  RefI("ff",16);
  RefI("0b101",16);
  RefI("0d10",16);
  RefI("0d10",13);
  RefI("0d10",14);
  RefI("0b11",11);
  RefI("0b11",12);
  RefI("0x10",36);
  RefI("0x10",8);
  RefI("zZ{",36);
  RefI("1012",2);
  RefI("778",8);
  RefI("12",1);
  RefI("12",37);
  RefI("12",0);
  RefI("12",-10);
  RefI("1,000");
  for (i=2;i<=36;i+=7)
    RefI("19azAZ",i);

  RefF("");
  RefF("0");
  RefF("1");
  RefF("-1");
  RefF("  \t12.5x");
  RefF("1.5e3");
  RefF("1.5E-3");
  RefF("1e");
  RefF("1e-");
  RefF("1e+5");
  RefF(".5");
  RefF("5.");
  RefF("-.25e2");
  RefF("--1");
  RefF("+1");
  RefF("- 1");
  RefF("1.2.3");
  RefF("1e2e3");
  RefF("1e2.5");
  RefF("3.14159265358979");
  RefF("0.1");
  RefF("0.3");
  RefF("123456789.123456789");
  RefF("0.123456789012345678");
  RefF("123456789012345678.5");
  RefF("9007199254740993");
  RefF("9223372036854775807");
  RefF("9223372036854775808");
  RefF("12345678901234567890");
  RefF("1e308");
  RefF("1e309");
  RefF("1e-308");
  RefF("1e-309");
  RefF("17e-325");
  RefF("1.7976931348623157e308");
  RefF("4.9e-324");
  RefF("2.5e22");
  RefF("7e22");
  RefF("1e23");
  RefF("6.02214076e23");
  RefF("6.62607015e-34");
  RefF("inf");
  RefF("-inf");
  RefF(" infinity");
  RefF("INF");
  RefF("in");
  RefF2("\xEC","\xEC");
  RefF2("x\xEC","x\xEC");
  RefF2("-1\xEC5","-1\xEC5");
  RefF2("\xEC\xEC","\xEC\xEC");
  RefF("abc");
  RefF("1,5");

  RefDate("12/15/2023");
  RefDate("12/15/23");
  RefDate(" 2 / 29 / 2024 ");
  RefDate("2/29/2023");
  RefDate("1/1/0");
  RefDate("1/1/99");
  RefDate("1/1/100");
  RefDate("1/1/-5");
  RefDate("1/1/1900+10");
  RefDate("1/1/1900-10");
  RefDate("0/1/2023");
  RefDate("0/1/2024");
  RefDate("13/1/2023");
  RefDate("6/0/2023");
  RefDate("6/300/2023");
  RefDate("a/b/c");
  RefDate("//");
  RefDate("3/4/5/6");
  RefDate("sm(7/20/2021)");
  RefDate("EM(7/20/2021)");
  RefDate("SY(7/20/2021)");
  RefDate("EY(7/20/2021)");
  RefDate("EM(12/5/2022)");
  RefDate("EM(12/5/2023)");
  RefDate("EM(2/5/2024)");
  RefDate("SM(7/20/2021)+3");
  RefDate("SM(7/20/2021+3)-1");
  RefDate("EY(7/20/2021-400)+1");
  RefDate("SM(7/20/2021");
  RefDate("7/20/2021)+2");
  RefDate("XM(7/20/2021)");
  RefDate("SM (7/20/2021)x+2");

  RefDay("*");
  RefDay("*+7");
  RefDay("*-20");
  RefDay("* + 1");
  RefDay("*5");
  RefDay("*+0x10");
  RefDay("SM(*)");
  RefDay("EM(*)");
  RefDay("EM(*-20)");
  RefDay("SY(*)");
  RefDay("EY(*)+1");
  RefDay("SM(*-7)+3");
  RefDay("7/4");
  RefDay("7/4+2");
  RefDay("EM(2/10)-1");
  RefDay("12");
  RefDay("");
  RefDay("x");
  RefDay("SM(");

  ScanI("12 34 56","%d %d %d");
  ScanI("12,34","%d,%d");
  ScanI("-7","%d");
  ScanI("7","%d",0);
  ScanI("1 2","%d %d",1);
  ScanI("1 2 3 4","%d %d %d %d");
  ScanI("","%d");
  ScanI("abc","%d");
  ScanI("  42","%d");
  ScanI("x=5;y=6","x=%d;y=%d");
  ScanI("x=5;y=6","a=%d;b=%d");
  ScanI("x=5;y=6","%d;%d");
  ScanI("12345","%2d%3d");
  ScanI("12345","%2d%d");
  ScanI("12345","%-2d%02d%d");
  ScanI("12","%5d");
  ScanI("123456","%3.2d%d");
  ScanI("123456","%.2d%d");
  ScanI("ff 0x10 g","%X %X %X");
  ScanI("101 0b11 12","%b %b %b");
  ScanI("0b11 0x11 0d11","%d %d %d");
  ScanI("50%7","%d%%%d");
  ScanI("5%7","%%%d");
  ScanI("1 2 3","%d %q %d");
  ScanI("1 2 3","%d %u %d");
  ScanI("1 2 3","%d %x %d");
  ScanI("1 2","%ld %hd");
  ScanI("1-2-3","%d-%d-%d");
  ScanI("1--2","%d-%d");
  ScanI("1  2","%d %d");
  ScanI("a1b2","a%db%d");
  ScanI("12/15/2023 7/4/2021","%D %D");
  ScanI("EM(7/20/2021),5","%D,%d");
  ScanI("7","%z",1);
  ScanI("7","%Z",1);
  ScanI("7","%s",0);
  ScanI("7","%c",0);
  ScanI("7","%X",0);
  ScanI("7","%b",0);
  ScanI("7","%f",0);
  ScanI("7","%D",0);
  ScanI("7","%*d",0);
  ScanI("7","%1.*d",0);
  ScanI("7 8","%d %Z",2);

  ScanL("123456","%*d%d",2);
  ScanL("123456","%*d%d",0);
  ScanL("123456","%*d%d",-3);
  ScanL("123456","%3.*d%d",2);
  ScanL("123456","%7*d,%d",4);
  ScanL("123456","%*.3d%d",1);

  ScanC("ab","%c%c");
  ScanC("ab","%C%C");
  ScanC("a b","%c %C");
  ScanC("hello world","%c %C");
  ScanC("","%c");
  ScanC("xyz","%2c%1C");
  ScanC("{~","%C%C");

  ScanF("1.5 -2.5e3","%f %f");
  ScanF("1e3,inf","%e,%g");
  ScanF("12345","%2n%f");
  ScanF("0.1 x","%n %f");
  ScanF("3.25","%5.2f");
  ScanF("","%f");

  ScanZ("one","%z");
  ScanZ("zero","%z");
  ScanZ("uno","%z");
  ScanZ("two","%z");
  ScanZ("twelve","%z");
  ScanZ("tw","%z");
  ScanZ("t","%z");
  ScanZ("z","%z");
  ScanZ("o","%z");
  ScanZ("u","%z");
  ScanZ("@uno","%z");
  ScanZ("ONE","%z");
  ScanZ("three","%z");
  ScanZ("","%z");
  ScanZ("one two","%z");
  ScanZ("one two","%3z");
  ScanZ("twelve!","%z!");

  ScanDef("red","%Z");
  ScanDef("green","%Z");
  ScanDef("grn","%Z");
  ScanDef("blue","%Z");
  ScanDef("b","%Z");
  ScanDef("gr","%Z");
  ScanDef("g","%Z");
  ScanDef("pink","%Z");
  ScanDef("blue sky","%Z sky");

  ScanS("hello world","%s %s");
  ScanS("hello","%s");
  ScanS("key=value;","%s=%s;");
  ScanS("abcdef","%3s%s");
  ScanS("abc","%5s");
  ScanS("a,b","%s");
  ScanS("","%s");
  ScanS("a  b","%s %s");
  ScanS("tab\there","%s\t%s");
  ScanS("say \"hi\" now","say %s now");
  ScanS("x","%s%s%s");
}

DefineLstLoad("ST_SCAN_REF","red\0green\0@grn\0blue\0");
RefScan;
