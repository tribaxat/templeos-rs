//Prints the sizes of the blocks HeapLog lists while kernel functions that the port
//implements in klib allocate and free: a hash table, a FIFO, CompressBuf and ExpandBuf,
//a directory listing and a file read (issue #163). Each stage line holds the sorted MSize
//of every block in HeapLog's table; caller columns are left out, as they differ.
//Run with tools/scripts/tos_ref.py on the original, and typed into a terminal of the port;
//it prints the result and sends it to RawPrint, which the port logs on COM1.
#define HLR_MAX 256

I64 HLRSnap(I64 *dst)
{//Sizes of the blocks HeapLog holds, without allocating.
  I64 i,n=0;
  CHeapLog *tmphl;
  for (i=0;i<HL_HASH_SIZE;i++) {
    tmphl=heaplog_head[i].next;
    while (tmphl!=&heaplog_head[i]) {
      if (n<HLR_MAX)
	dst[n++]=MSize(tmphl->addr);
      tmphl=tmphl->next;
    }
  }
  return n;
}

I64 HLRCmp(I64 a,I64 b)
{
  return a-b;
}

U0 HLRLine(U8 *buf,U8 *name,I64 *sz,I64 n)
{
  I64 i;
  QSortI64(sz,n,&HLRCmp);
  CatPrint(buf,"%s n=%d:",name,n);
  for (i=0;i<n;i++)
    CatPrint(buf," %X",sz[i]);
  CatPrint(buf,"\n");
}

U0 HeapLogRef()
{
  I64 s0[HLR_MAX],s1[HLR_MAX],s2[HLR_MAX],s3[HLR_MAX],n0,n1,n2,n3,size;
  CHashTable *h;
  CFifoU8 *f;
  CFifoI64 *f64;
  U8 *src,*arc,*ex,*txt,*buf;
  CDirEntry *de;
  HeapLog(ON);
  n0=HLRSnap(s0);
  src=MAlloc(3000);
  MemSet(src,'a',3000);
  h=HashTableNew(64);
  f=FifoU8New(32);
  f64=FifoI64New(16);
  arc=CompressBuf(src,3000);
  ex=ExpandBuf(arc);
  de=FilesFind("/Demo/Games/*");
  txt=FileRead("/Doc/Charter.DD",&size);
  n1=HLRSnap(s1);
  HashTableDel(h);
  FifoU8Del(f);
  FifoI64Del(f64);
  Free(ex);
  n2=HLRSnap(s2);
  Free(arc);
  DirTreeDel(de);
  Free(txt);
  Free(src);
  n3=HLRSnap(s3);
  HeapLog(OFF);
  buf=CAlloc(0x10000);
  HLRLine(buf,"start",s0,n0);
  HLRLine(buf,"alloc",s1,n1);
  HLRLine(buf,"part",s2,n2);
  HLRLine(buf,"freed",s3,n3);
  "%s",buf;
  RawPrint(0,"%s",buf);
  Free(buf);
}

HeapLogRef;
