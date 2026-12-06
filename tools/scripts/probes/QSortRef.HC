//Prints inputs and results of QSortI64 and QSort as "name(args)=result" lines, numbers in hex.
//Run with: py -I tools/scripts/tos_ref.py run tools/scripts/probes/QSortRef.HC
//The output is kept in klib/tests/ref/QSort.txt and checked by the tests of klib/src/qsort.rs.
//Both comparisons ignore the low bits of an element, so the order of equal keys shows.
I64 qs_seed=1;

I64 Nxt()
{
  qs_seed=(qs_seed*1103515245+12345)&0x7FFFFFFF;
  return qs_seed>>16;
}

I64 Key(I64 i,I64 n,I64 keys,I64 mode)
{//mode 0 random, 1 ascending, 2 descending
  if (!mode)
    return Nxt()%keys;
  if (mode==1)
    return (i*keys)/n;
  return ((n-1-i)*keys)/n;
}

I64 CmpI(I64 e1,I64 e2)
{
  return (e1>>8)-(e2>>8);
}

I64 CmpB(U8 *e1,U8 *e2)
{
  return (*e1>>4)-(*e2>>4);
}

U0 SortI(I64 n,I64 keys,I64 mode)
{
  I64 i,*a=MAlloc((n+1)*8);
  for (i=0;i<n;i++)
    a[i]=(Key(i,n,keys,mode)<<8)+(i&0xFF);
  "QSortI64(";
  for (i=0;i<n;i++) {
    if (i) ",";
    "%X",a[i];
  }
  ")=";
  QSortI64(a,n,&CmpI);
  for (i=0;i<n;i++) {
    if (i) ",";
    "%X",a[i];
  }
  "\n";
  Free(a);
}

U0 SortB(I64 n,I64 w,I64 keys,I64 mode)
{
  I64 i,j;
  U8 *b=MAlloc(n*w+1);
  for (i=0;i<n;i++) {
    b[i*w]=(Key(i,n,keys,mode)<<4)+(i&15);
    for (j=1;j<w;j++)
      b[i*w+j]=(i+j*31)&0xFF;
  }
  "QSort(%X,",w;
  for (i=0;i<n*w;i++)
    "%02X",b[i];
  ")=";
  QSort(b,n,w,&CmpB);
  for (i=0;i<n*w;i++)
    "%02X",b[i];
  "\n";
  Free(b);
}

I64 qs_n[10]={0,1,2,3,5,16,17,40,64,150},qs_w[8]={0,1,2,3,4,8,16,24};

U0 QSortRef()
{
  I64 i,j,mode;
  for (i=0;i<10;i++)
    for (mode=0;mode<3;mode++) {
      SortI(qs_n[i],1,mode);
      SortI(qs_n[i],3,mode);
      SortI(qs_n[i],16,mode);
      SortI(qs_n[i],1000,mode);
    }
  for (j=0;j<8;j++)
    for (i=0;i<9;i++)
      for (mode=0;mode<3;mode++) {
	SortB(qs_n[i],qs_w[j],3,mode);
	SortB(qs_n[i],qs_w[j],16,mode);
      }
}

DocMax(1000000); //the terminal keeps few lines otherwise
QSortRef;
