//Prints heap facts for klib/src/mem.rs: for each size the MSize, the MSize2 and the page
//count of an allocation that gets blocks of its own; then aligned allocations.
//Run with tools/scripts/tos_ref.py; the output is klib/tests/ref/Heap.txt.
I64 hr_sizes[25]={0,1,7,8,9,15,16,17,100,500,1000,1007,1008,1009,1023,1024,1500,2000,
  5000,65536,100000,130000,131000,1000000,5000000};
I64 hr_al[18]={100,16,0, 100,64,0, 100,4096,0, 1000,64,8, 5000,512,0, 16,16,0};

U0 HeapRef()
{
  I64 i,n,pags;
  U8 *p;
  for (i=0;i<25;i++) {
    n=hr_sizes[i];
    p=MAlloc(n);
    pags=0;
    if (MSize2(p)>=MEM_HEAP_HASH_SIZE)
      pags=(p-sizeof(CMemUsed)-sizeof(CMemBlk))(CMemBlk *)->pags;
    "size %d %d %d %d\n",n,MSize(p),MSize2(p),pags;
    Free(p);
  }
  for (i=0;i<18;i+=3) {
    p=MAllocAligned(hr_al[i],hr_al[i+1],,hr_al[i+2]);
    "aligned %d %d %d %d %d %d\n",hr_al[i],hr_al[i+1],hr_al[i+2],
	  p&(hr_al[i+1]-1),MSize(p),MSize2(p);
    Free(p);
  }
}
HeapRef;
