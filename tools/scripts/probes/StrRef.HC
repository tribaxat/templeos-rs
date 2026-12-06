//Prints results of the string functions of Kernel/StrA.HC and Kernel/StrB.HC, and of Str2I64 and
//Str2F64 (Kernel/StrScan.HC), as "Name(args)=result" lines. Strings are quoted with %Q, a list
//shows a | after each entry, a pointer result is an offset into its argument or -1.
//Run with: py -I tools/scripts/tos_ref.py run tools/scripts/probes/StrRef.HC
//The output is kept in klib/tests/ref/Str.txt; the tests in klib/src/str.rs recompute every line.
U0 PL(U8 *l)
{
  while (*l) {
    "%\dQ|",l;
    l+=StrLen(l)+1;
  }
}

I64 Ix(U8 *p,U8 *base)
{
  if (p) return p-base;
  return -1;
}

U0 TCmp(U8 *a,U8 *b,I64 n)
{
  I64 f;
  "StrCmp(\"%\dQ\",\"%\dQ\")=%d\n",a,b,StrCmp(a,b);
  "StrICmp(\"%\dQ\",\"%\dQ\")=%d\n",a,b,StrICmp(a,b);
  "StrNCmp(\"%\dQ\",\"%\dQ\",%d)=%d\n",a,b,n,StrNCmp(a,b,n);
  "StrNICmp(\"%\dQ\",\"%\dQ\",%d)=%d\n",a,b,n,StrNICmp(a,b,n);
  "StrMatch(\"%\dQ\",\"%\dQ\")=%d\n",a,b,Ix(StrMatch(a,b),b);
  "StrIMatch(\"%\dQ\",\"%\dQ\")=%d\n",a,b,Ix(StrIMatch(a,b),b);
  for (f=0;f<8;f++)
    "StrFind(\"%\dQ\",\"%\dQ\",%d)=%d\n",a,b,f,Ix(StrFind(a,b,f),b);
}

U0 TWild(U8 *a,U8 *b)
{
  "WildMatch(\"%\dQ\",\"%\dQ\")=%d\n",a,b,WildMatch(a,b);
}

U0 TOcc(U8 *a,U8 *b)
{
  U8 buf[256],dst[256];
  "StrOcc(\"%\dQ\",%d)=%d\n",a,*b,StrOcc(a,*b);
  "StrFirstOcc(\"%\dQ\",\"%\dQ\")=%d\n",a,b,Ix(StrFirstOcc(a,b),a);
  "StrLastOcc(\"%\dQ\",\"%\dQ\")=%d\n",a,b,Ix(StrLastOcc(a,b),a);
  StrCpy(buf,a);
  StrFirstRem(buf,b,dst);
  "StrFirstRem(\"%\dQ\",\"%\dQ\")=\"%\dQ\",\"%\dQ\"\n",a,b,dst,buf;
  StrCpy(buf,a);
  StrLastRem(buf,b,dst);
  "StrLastRem(\"%\dQ\",\"%\dQ\")=\"%\dQ\",\"%\dQ\"\n",a,b,dst,buf;
}

U0 TUtil1(U8 *a,I64 f)
{
  U8 buf[256];
  StrCpy(buf,a);
  "StrUtil(\"%\dQ\",%d)=\"%\dQ\"\n",a,f,StrUtil(buf,f);
}

U0 TUtil(U8 *a)
{
  I64 i;
  U8 buf[256],*st;
  TUtil1(a,0);
  for (i=0;i<11;i++)
    if (i!=8 && i!=9) //SUF_T2S and SUF_SCALE_INDENT are MStrUtil's
      TUtil1(a,1<<i);
  TUtil1(a,SUF_REM_LEADING|SUF_REM_TRAILING);
  TUtil1(a,SUF_REM_CTRL_CHARS|SUF_SINGLE_SPACE|SUF_REM_TRAILING);
  TUtil1(a,SUF_REM_SPACES|SUF_SINGLE_SPACE);
  TUtil1(a,SUF_TO_UPPER|SUF_TO_LOWER);
  TUtil1(a,SUF_SINGLE_SPACE|SUF_S2T|SUF_SAFE_DOLLAR);
  "Spaces2Tabs(\"%\dQ\")=%d",a,Spaces2Tabs(buf,a);
  ",\"%\dQ\"\n",buf;
  st=Tabs2Spaces(a);
  "Tabs2Spaces(\"%\dQ\")=\"%\dQ\"\n",a,st;
  for (i=-25;i<=200;i+=75) {
    st=ScaleIndent(a,i/100.0);
    "ScaleIndent(\"%\dQ\",%d)=\"%\dQ\"\n",a,i,st;
  }
  st=MStrUtil(a,SUF_T2S);
  "MStrUtil(\"%\dQ\",%d,0)=\"%\dQ\"\n",a,SUF_T2S,st;
  st=MStrUtil(a,SUF_SCALE_INDENT,0.5);
  "MStrUtil(\"%\dQ\",%d,50)=\"%\dQ\"\n",a,SUF_SCALE_INDENT,st;
  st=MStrUtil(a,SUF_T2S|SUF_SCALE_INDENT|SUF_REM_TRAILING|SUF_TO_UPPER,2.0);
  "MStrUtil(\"%\dQ\",%d,200)=\"%\dQ\"\n",a,SUF_T2S|SUF_SCALE_INDENT|SUF_REM_TRAILING|SUF_TO_UPPER,st;
}

U0 TLst(U8 *needle,U8 *l)
{
  I64 i;
  for (i=0;i<4;i++) {
    "LstMatch(\"%\dQ\",\"",needle;
    PL(l);
    "\",%d)=%d\n",i,LstMatch(needle,l,i);
  }
}

U0 TLstSub(U8 *l)
{
  I64 i;
  for (i=-1;i<6;i++) {
    "LstSub(%d,\"",i;
    PL(l);
    "\")=%d\n",Ix(LstSub(i,l),l);
  }
}

U0 TFlags(I64 f,U8 *l,U8 *src)
{
  I64 f0=f;
  try {
    ScanFlags(&f,l,src);
    "ScanFlags(%d,\"",f0;
    PL(l);
    "\",\"%\dQ\")=%d\n",src,f;
  } catch {
    Fs->catch_except=TRUE;
    "ScanFlags(%d,\"",f0;
    PL(l);
    "\",\"%\dQ\")=throw\n",src;
  }
}

U0 TPrintFlags(U8 *l,I64 f)
{
  U8 buf[512];
  "StrPrintFlags(\"";
  PL(l);
  "\",%d)=\"%\dQ\"\n",f,StrPrintFlags(buf,l,f);
}

U0 THex(I64 num,I64 width)
{
  U8 buf[32];
  *StrPrintHex(buf,num,width)=0;
  "StrPrintHex(%d,%d)=\"%s\"\n",num,width,buf;
}

U0 TI64(U8 *st)
{
  I64 i,r,radixes[9]; //HolyC has no initialised local arrays
  U8 *end;
  radixes[0]=10; radixes[1]=16; radixes[2]=2; radixes[3]=8; radixes[4]=36;
  radixes[5]=12; radixes[6]=1; radixes[7]=37; radixes[8]=11;
  for (i=0;i<9;i++) {
    r=Str2I64(st,radixes[i],&end);
    "Str2I64(\"%\dQ\",%d)=%d,%d\n",st,radixes[i],r,end-st;
  }
}

U0 TF64(U8 *st)
{
  U8 *end;
  F64 d=Str2F64(st,&end);
  I64 *p=&d;
  "Str2F64(\"%\dQ\")=%016X,%d\n",st,*p,end-st;
}

U0 TBmp(U8 *name,U32 *bmp)
{
  I64 i;
  "%s=",name;
  for (i=0;i<16;i++)
    "%08X",bmp[i];
  "\n";
}

U0 TAll()
{
  U8 hi[4],*end;
  F64 d;
  I64 *p=&d;

  TBmp("char_bmp_alpha",char_bmp_alpha);
  TBmp("char_bmp_alpha_numeric",char_bmp_alpha_numeric);
  TBmp("char_bmp_alpha_numeric_no_at",char_bmp_alpha_numeric_no_at);
  TBmp("char_bmp_word",char_bmp_word);
  TBmp("char_bmp_filename",char_bmp_filename);
  TBmp("char_bmp_dec_numeric",char_bmp_dec_numeric);
  TBmp("char_bmp_hex_numeric",char_bmp_hex_numeric);
  TBmp("char_bmp_white_space",char_bmp_white_space);
  TBmp("char_bmp_non_eol_white_space",char_bmp_non_eol_white_space);
  TBmp("char_bmp_zero_cr_nl_cursor",char_bmp_zero_cr_nl_cursor);
  TBmp("char_bmp_zero_tab_cr_nl_cursor",char_bmp_zero_tab_cr_nl_cursor);
  TBmp("char_bmp_zero_tab_cr_nl_cursor_dollar",char_bmp_zero_tab_cr_nl_cursor_dollar);
  TBmp("char_bmp_macro",char_bmp_macro);
  TBmp("char_bmp_printable",char_bmp_printable);
  TBmp("char_bmp_displayable",char_bmp_displayable);
  TBmp("char_bmp_safe_dollar",char_bmp_safe_dollar);
  TBmp("char_bmp_non_eol",char_bmp_non_eol);

  TCmp("","",0);		TCmp("","a",1);		TCmp("a","",1);
  TCmp("abc","abc",3);		TCmp("abc","abd",2);	TCmp("abd","abc",3);
  TCmp("abc","ABC",5);		TCmp("ABC","abd",3);	TCmp("abc","abcd",3);
  TCmp("abcd","abc",4);		TCmp("abc","abcd",-1);	TCmp("Z","a",1);
  TCmp("z","[",1);		TCmp("a{","A[",2);	TCmp("@","`",1);
  TCmp("ab","xxabab",2);	TCmp("aB","xxAbab",0);	TCmp("abc","ababc",1);
  TCmp("aab","aaab",2);		TCmp("ab","ab cab ab_ ab",2);
  TCmp("ab","xab ab1 ab",2);	TCmp("ab","1ab",2);	TCmp("ab","abab",2);
  TCmp("AB","xab,ab",2);	TCmp("i","hi i2 i",1);	TCmp("","ab 1",1);
  TCmp("ab","ab",2);		TCmp("abc","xabc",3);	TCmp("abc","xabcabc.",3);
  TCmp("a","aaa",1);		TCmp("ab","aab",2);	TCmp("x","",1);
  hi[0]=0xE9; hi[1]=0; hi[2]=0xC9; hi[3]=0; //bytes above 127 are compared unsigned and have no case
  "StrCmp(\"\\xE9\",\"a\")=%d\n",StrCmp(hi,"a");
  "StrCmp(\"a\",\"\\xE9\")=%d\n",StrCmp("a",hi);
  "StrICmp(\"\\xE9\",\"\\xC9\")=%d\n",StrICmp(hi,hi+2);
  "StrNCmp(\"\\xE9\",\"\\xC9\",1)=%d\n",StrNCmp(hi,hi+2,1);
  "StrNICmp(\"\\xE9\",\"z\",1)=%d\n",StrNICmp(hi,"z",1);
  "StrIMatch(\"\\xC9\",\"\\xE9\")=%d\n",Ix(StrIMatch(hi+2,hi),hi);
  "StrOcc(\"abca\",353)=%d\n",StrOcc("abca",353);
  "StrOcc(\"abca\",-159)=%d\n",StrOcc("abca",-159);

  TWild("","");		TWild("","*");		TWild("","?");		TWild("a","");
  TWild("abc","abc");	TWild("abc","a?c");	TWild("abc","a*");	TWild("abc","*c");
  TWild("abc","*");	TWild("abc","a*c");	TWild("abc","a*d");	TWild("abc","???");
  TWild("abc","??");	TWild("abc","????");	TWild("abc","abc*");	TWild("abc","*abc");
  TWild("abcbc","a*bc");	TWild("abcbd","a*bd");	TWild("aXbXc","*X*c");
  TWild("Test.HC.Z","*.HC*");	TWild("Test.HC.Z","*.Z");	TWild("Test.TXT","*.HC*");
  TWild("abab","*ab");	TWild("aab","*ab");	TWild("abc","ABC");	TWild("abc","a**c");
  TWild("abc","*?c");	TWild("mississippi","m*issip*");	TWild("mississippi","*sip*i");
  TWild("abcd","a*c?");	TWild("abc","ab");	TWild("ab","abc");	TWild("a*c","a*c");
  TWild("xay","*a?");	TWild("xayaz","*a?");	TWild("ab","a*?");

  TOcc("","a");		TOcc("abc","");		TOcc("a/b/c","/");	TOcc("abc","/");
  TOcc("/abc","/");	TOcc("abc/","/");	TOcc("a.b/c:d",":/.");	TOcc("aXbxc","x");
  TOcc("key=val=x","=");	TOcc("//","/");	TOcc("abc","cba");

  TUtil("");
  TUtil(" ");
  TUtil("   ");
  TUtil("  Hello  World \t ");
  TUtil("\tTab\tSep\n Line2 \r\n");
  TUtil("a\x01\x02b\x1Ec\x1Fd\x7Fe~");
  TUtil("MiXeD [`{@ Case az AZ");
  TUtil("cost \d5 100% \"q\" \\");
  TUtil("        eight");
  TUtil("       seven");
  TUtil("a       b");
  TUtil("ab      c       d                 e");
  TUtil("a  b   c    d     e      f       g        h");
  TUtil("    \tx");
  TUtil("       \tx");
  TUtil("abcdefg \tx");
  TUtil("abcdefg  x");
  TUtil("\t  indent");
  TUtil("  \t \tmixed  tail  ");
  TUtil("a\tbb\tccccccc\tdddddddd\te");
  TUtil("            twelve\tx  ");
  TUtil("x");
  TUtil(" x");

  TLst("","");			TLst("a","");			TLst("","one\0two\0");
  TLst("one","one\0two\0");	TLst("two","one\0two\0");	TLst("t","one\0two\0three\0");
  TLst("th","one\0two\0three\0");	TLst("ONE","one\0two\0");	TLst("on","one\0once\0on\0");
  TLst("on","on\0one\0once\0");	TLst("o","one\0once\0two\0");	TLst("uno","one\0@uno\0two\0");
  TLst("two","one\0@uno\0two\0");	TLst("u","one\0@uno\0two\0");	TLst("u","@uno\0one\0");
  TLst("ones","one\0two\0");	TLst("x","one\0two\0");	TLst("Tw","one\0tWo\0twx\0");
  TLst("","one\0");		TLst("@uno","one\0@uno\0");	TLst("","@\0one\0");
  TLstSub("");			TLstSub("one\0");		TLstSub("one\0two\0three\0");
  TLstSub("one\0@uno\0two\0@dos\0@zwei\0three\0");		TLstSub("@a\0b\0");
  TLstSub("a\0@b\0");

  TFlags(0,"R\0L\0Dump\0Scan\0","+Dump-R");	TFlags(1,"R\0L\0Dump\0Scan\0","+Dump-R");
  TFlags(0,"R\0L\0Dump\0Scan\0","");		TFlags(5,"R\0L\0Dump\0Scan\0","junk");
  TFlags(0,"R\0L\0Dump\0Scan\0","+R+L +Scan");	TFlags(15,"R\0L\0Dump\0Scan\0","-L\x1F-Scan x");
  TFlags(0,"R\0L\0Dump\0Scan\0","+X");		TFlags(3,"R\0L\0Dump\0Scan\0","-R+X");
  TFlags(0,"R\0L\0Dump\0Scan\0","+D");		TFlags(0,"R\0L\0Dump\0Scan\0","+");
  TFlags(0,"R\0L\0Dump\0Scan\0","++R");		TFlags(0,"R\0L\0Dump\0Scan\0","+-R");
  TFlags(0,"R\0","++R");			TFlags(1,"R\0","-");
  TFlags(0,"R\0L\0Dump\0Scan\0","x+Scan y-Scan+L,z");
  TFlags(0,"Dump\0Dup\0","+Du");		TFlags(0,"R\0@Rec\0L\0","+Rec+L");
  TFlags(0,"R\0L\0Dump\0Scan\0","+r");
  TPrintFlags("R\0L\0Dump\0Scan\0",0);	TPrintFlags("R\0L\0Dump\0Scan\0",5);
  TPrintFlags("R\0L\0Dump\0Scan\0",15);	TPrintFlags("R\0L\0Dump\0Scan\0",0x32);
  TPrintFlags("R\0@Rec\0L\0",3);	TPrintFlags("",1);
  TPrintFlags("R\0L\0",0x8000000000000001);

  THex(0,0);	THex(0,1);	THex(255,2);	THex(0x1234ABCD,8);	THex(0x1234ABCD,4);
  THex(-1,16);	THex(-1,20);	THex(0x123,6);	THex(0x8000000000000000,17);

  TI64("");	TI64("0");	TI64("123");	TI64("-123");	TI64("--5");	TI64("-+-+7");
  TI64("+42");	TI64("  \t\n 17 ");	TI64("0x20");	TI64("0X1f");	TI64("0b1010");
  TI64("0B11");	TI64("0d123");	TI64("0D99");	TI64("0o18");	TI64("0b101z");
  TI64("-0x10");	TI64("0-5");	TI64("00x10");	TI64("0x");	TI64("0b2");
  TI64("12ab");	TI64("zz");	TI64("Zz9");	TI64("9a");	TI64("1 2");
  TI64("9223372036854775807");	TI64("9223372036854775808");	TI64("18446744073709551616");
  TI64("-9223372036854775808");	TI64("0xFFFFFFFFFFFFFFFF");	TI64("0x1FFFFFFFFFFFFFFFF");
  TI64("12.5");	TI64("- 5");	TI64("\x1F8");	TI64("7:8");	TI64("0xg");	TI64("0d");
  TI64("x10");	TI64("b1");	TI64("0bd");	TI64("0@");	TI64("1010102");

  TF64("");	TF64("0");	TF64("1");	TF64("-1");	TF64("123");	TF64("1.5");
  TF64("-2.25");	TF64(".5");	TF64("5.");	TF64("1e3");	TF64("1E3");	TF64("1e-3");
  TF64("1.5e2");	TF64("-1.5e-2");	TF64("  \t42x");	TF64("3.14159265358979");
  TF64("0.1");	TF64("0.3");	TF64("1e308");	TF64("1e309");	TF64("1e-308");
  TF64("1e-309");	TF64("123456789012345678");	TF64("9223372036854775807");
  TF64("9223372036854775808");	TF64("0.000000000000000001");	TF64("inf");	TF64("-inf");
  TF64("infinity");	TF64("Inf");	TF64("in");	TF64("-");	TF64("--1");	TF64("+1");
  TF64("1e+3");	TF64("1e");	TF64("e5");	TF64("1.2.3");	TF64("1e2e3");	TF64("abc");
  TF64("1e--2");	TF64("-0");	TF64("-.e");	TF64("12abc");	TF64("1.25E1z");
  TF64("6.02e23");	TF64("4.9e-324");	TF64("- 1");
  //"1.7976931348623157e308" is left out: the original multiplies in x87 extended precision and
  //gets 7FEFFFFFFFFFFF1E, the SSE2 multiply of the port gets 7FEFFFFFFFFFFF1D (plan decision 3).
  hi[0]=0xEC; hi[1]=0; //the infinity character is tested one byte late (Kernel/StrScan.HC:80)
  d=Str2F64(hi,&end);
  "Str2F64(\"\\xEC\")=%016X,%d\n",*p,end-hi;
  hi[0]='5'; hi[1]=0xEC; hi[2]='7'; hi[3]=0;
  d=Str2F64(hi,&end);
  "Str2F64(\"5\\xEC7\")=%016X,%d\n",*p,end-hi;
  hi[0]='-';
  d=Str2F64(hi,&end);
  "Str2F64(\"-\\xEC7\")=%016X,%d\n",*p,end-hi;
}

TAll;
