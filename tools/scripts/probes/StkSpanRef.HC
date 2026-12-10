//Prints what CallStkGrow gives Demo/StkGrow.HC's exact grows (issue #173): the
//grown stack's stk_size, its MSize, the bytes each level of the recursion takes and
//the stack left at the deepest level. Run with -m 1024.
#define DEPTH (2*1024*1024)
I64 top_rsp,low_unused,low_rsp;
I64 R2(I64 n)
{
  if (n) return 1+R2(n-1);
  low_unused=UnusedStk;low_rsp=GetRSP;
  return 0;
}
I64 R3(I64 n,I64 lo,I64 hi)
{
  if (lo<=n<hi) return 1+R3(n-1,lo,hi);
  else if (n) return R3(n-1,lo,hi);
  low_unused=UnusedStk;low_rsp=GetRSP;
  return 0;
}
I64 Span2(I64 n)
{
  CTaskStk *s=Fs->stk;
  I64 r;
  top_rsp=GetRSP;
  r=R2(n);
  "span2 req=%d stk_size=%d msize=%d per_level=%d left=%d r=%X\n",
	DEPTH*16+0x800,s->stk_size,MSize(s),(top_rsp-low_rsp)/DEPTH,low_unused,r;
  return r;
}
I64 Span3(I64 n,I64 lo,I64 hi)
{
  CTaskStk *s=Fs->stk;
  I64 r;
  top_rsp=GetRSP;
  r=R3(n,lo,hi);
  "span3 req=%d stk_size=%d msize=%d per_level=%d left=%d r=%X\n",
	DEPTH*32+0x800,s->stk_size,MSize(s),(top_rsp-low_rsp)/DEPTH,low_unused,r;
  return r;
}
I64 SpanS(I64 n)
{
  "spans req=%d stk_size=%d msize=%d\n",0x1000800,Fs->stk->stk_size,MSize(Fs->stk);
  return n;
}
CallStkGrow(0x1000800,0x1000800,&SpanS,0);
CallStkGrow(DEPTH*16+0x800,DEPTH*16+0x800,&Span2,DEPTH);
CallStkGrow(DEPTH*32+0x800,DEPTH*32+0x800,&Span3,DEPTH,1000,2000);
