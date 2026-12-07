//Prints what CompressBuf (Kernel/Compress.HC) makes of generated buffers, as
//"CompressBuf(mode,size,seed)=type,compressed_size,hash,expands" lines: hash is over the
//whole compressed buffer, expands is 1 when ExpandBuf gives the buffer back. A buffer of
//at most 64 bytes is also printed in hex after another comma.
//Run with: py -I tools/scripts/tos_ref.py run tools/scripts/probes/CompressRef.HC
//The output is kept in klib/tests/ref/Compress.txt; a test in klib/src/compress.rs recomputes it.
I64 cr_seed;

I64 Nxt()
{
  cr_seed=(cr_seed*1103515245+12345)&0x7FFFFFFF;
  return cr_seed>>16;
}

U0 Fill(U8 *b,I64 n,I64 seed,I64 mode)
{//mode 0 one letter, 1 four letters, 2 six bytes over 127, 3 any byte, 4 words
  I64 i;
  cr_seed=seed;
  for (i=0;i<n;i++)
    switch (mode) {
      case 0: b[i]='a'; break;
      case 1: b[i]='a'+Nxt()%4; break;
      case 2: b[i]=0xC0+Nxt()%6; break;
      case 3: b[i]=Nxt()&0xFF; break;
      case 4:
	if (Nxt()%5)
	  b[i]='a'+Nxt()%26;
	else
	  b[i]=' ';
	break;
    }
}

U0 One(I64 mode,I64 n,I64 seed)
{
  I64 i,h=0;
  U8 *src=MAlloc(n+8),*back;
  CArcCompress *arc;
  Fill(src,n,seed,mode);
  arc=CompressBuf(src,n);
  for (i=0;i<arc->compressed_size;i++)
    h=(h*33+arc(U8 *)[i])&0xFFFFFFFF;
  back=ExpandBuf(arc);
  "CompressBuf(%d,%d,%d)=%d,%d,%X,%d",mode,n,seed,arc->compression_type,
	arc->compressed_size,h,!MemCmp(src,back,n) && arc->expanded_size==n;
  if (arc->compressed_size<=64) {
    ",";
    for (i=0;i<arc->compressed_size;i++)
      "%02X",arc(U8 *)[i];
  }
  "\n";
  Free(back);
  Free(arc);
  Free(src);
}

I64 cr_n[16]={0,1,2,3,4,5,9,20,47,100,513,3000,20000,60000,150000,400000};

U0 CompressRef()
{
  I64 i,mode;
  for (mode=0;mode<5;mode++)
    for (i=0;i<16;i++) {
      One(mode,cr_n[i],1);
      One(mode,cr_n[i],7+i);
    }
}

DocMax(1000000); //the terminal keeps few lines otherwise
CompressRef;
