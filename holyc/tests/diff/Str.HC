//Memory and string functions that are assembly in the original.
U8 buf[32],buf2[32];
StrCpy(buf,"hello");
"%s %d\n",buf,StrLen(buf);
MemSet(buf2,'x',5);
buf2[5]=0;
"%s\n",buf2;
MemCpy(buf2,buf,3);
"%s\n",buf2;
"%d %d %d\n",StrCmp("abc","abd"),StrCmp("abd","abc"),StrCmp("abc","abc");
"%d %d %d\n",StrCmp("ab","abc"),StrCmp("abc","ab"),StrCmp("",".");
"%d %d\n",StrNCmp("abcx","abcy",3),StrNCmp("abcx","abcy",4);
"%d %d\n",MemCmp("abc","abd",2),MemCmp("abc","abd",3);
