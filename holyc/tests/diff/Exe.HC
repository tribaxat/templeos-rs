//Compile-time execution: #exe{}, StreamPrint, defines made at run time.
#exe {StreamPrint("I64 made=%d;",42);};
"%d\n",made;
I64 n=3;
I64 arr[n*2];
"%d\n",sizeof(arr);
I64 calls=0;
I64 Next()
{
  return ++calls;
}
I64 WithDft(I64 a=Next)
{
  return a;
}
"%d %d %d\n",WithDft,WithDft,calls;
DefineLoad("GREETING","\"hello\"");
"%s\n",GREETING;
DefinePrint("NUM","%d",6*7);
"%d %d\n",NUM,DefineCnt("NUM");
#exe {
  I64 i;
  for (i=0;i<3;i++)
    StreamPrint("\"%d \";",i);
};
'\n';
#if n==3
"n is three\n";
#else
"n is not three\n";
#endif
DefineLstLoad("LST","zero\0one\0@uno\0two\0");
"%S %Z %Z %d %d\n","GREETING",1,"LST",2,"LST",DefineCnt("LST"),DefineMatch("UNO","LST",LMF_IGNORE_CASE);
"%s\n",DefineSub(1,"LST");
