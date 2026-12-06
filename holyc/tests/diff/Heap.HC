//MAlloc, CAlloc, MSize and Free, without printing addresses.
I64 *a=MAlloc(10*sizeof(I64)),i;
for (i=0;i<10;i++)
  a[i]=i*i;
"%d %d\n",a[9],a[3];
U8 *z=CAlloc(64);
"%d %d\n",z[0],z[63];
Free(a);
Free(z);
Free(NULL);
"%d\n",MSize(NULL);
