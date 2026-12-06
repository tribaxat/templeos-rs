//Prints HashStr values and facts about the define lists of Kernel/KDefine.HC on the
//original, as "name(args)=result" lines. The output is kept in klib/tests/ref/Hash.txt
//and recomputed by the tests of klib/src/hash.rs.
U0 H(U8 *st)
{
  "HashStr(\"%Q\")=%d\n",st,HashStr(st);
}

U0 D(U8 *dname)
{
  I64 i,cnt=DefineCnt(dname);
  "DefineCnt(\"%s\")=%d\n",dname,cnt;
  for (i=-1;i<=cnt;i++)
    if (DefineSub(i,dname))
      "DefineSub(%d,\"%s\")=%Q\n",i,dname,DefineSub(i,dname);
    else
      "DefineSub(%d,\"%s\")=NULL\n",i,dname;
}

H("");
H("a");
H("ab");
H("Print");
H("ST_DAYS_OF_WEEK");
H("The quick brown fox jumps over the lazy dog, twice over, to fill 64 bits");
H("\xFF\xFE\x80\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF\xFF");
D("ST_OFF_ON");
D("ST_HTT_TYPES");
D("ST_DAYS_OF_WEEK");
D("ST_MONTHS");
D("ST_FILE_ATTRS");
D("ST_FILE_UTIL_FLAGS");
D("ST_BLKDEV_TYPES");
D("ST_DRV_TYPES");
D("ST_COLORS");
D("ST_INT_NAMES");
"DefineMatch(\"tuesday\")=%d,%d\n",DefineMatch("tuesday","ST_DAYS_OF_WEEK"),
  DefineMatch("tuesday","ST_DAYS_OF_WEEK",LMF_IGNORE_CASE);
"HashTypeNum=%d,%d\n",HashTypeNum(HashFind("ST_COLORS",Fs->hash_table,HTT_DEFINE_STR)),
  HashTypeNum(NULL);
