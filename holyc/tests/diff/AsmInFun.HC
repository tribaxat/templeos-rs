//asm{} blocks and single instructions inside functions: frame offsets of local
//variables and arguments, labels shared with goto, and a block that calls HolyC code.
I64 AsmSq(I64 a)
{
  return a*a;
}

I64 AsmLocals(I64 a,I64 b)
{
  I64 noreg x;
  I64 noreg y;
  x=a+1;
  y=b;
  asm {
	MOV	RAX,U64 &x[RBP]
	ADD	RAX,U64 &b[RBP]
	SHL	RAX,1
	MOV	U64 &y[RBP],RAX
  }
  return y+x;
}

I64 AsmLoop(I64 n)
{//Sum of the squares of 1 to n: the loop in asm, the square in HolyC.
  I64 noreg i;
  I64 noreg sum;
  sum=0;
  i=n;
  asm {
@@05:	PUSH	U64 &i[RBP]
	CALL	&AsmSq
	ADD	U64 &sum[RBP],RAX
	DEC	U64 &i[RBP]
	JNZ	@@05
  }
  return sum;
}

I64 AsmGoto(I64 a)
{//The block jumps to a label of the function.
  I64 noreg r;
  if (a<0)
    return -1;
  r=0;
  asm {
	CMP	U64 &a[RBP],0
	JE	ag_zero
	MOV	U64 &r[RBP],1
  }
  r+=10;
  goto ag_done;
ag_zero:
  r=100;
ag_done:
  return r;
}

I64 AsmGoto2(I64 a)
{//goto reaches a label of the block.
  I64 noreg r;
  r=a;
  if (a>5)
    goto ag_big;
  r+=1000;
  asm {
ag_big:	SHL	U64 &r[RBP],1
  }
  return r;
}

I64 AsmOne(I64 a)
{//Instructions as statements.
  I64 noreg r;
  r=a;
  MOV	RAX,U64 &r[RBP]
  IMUL2	RAX,3
  INC	RAX
  MOV	U64 &r[RBP],RAX
  return r;
}

I64 AsmCnt(I64 n)
{
  I64 noreg c;
  if (n<=0)
    return 0;
  c=0;
  MOV	RCX,U64 &n[RBP]
ac_lp:
  INC	U64 &c[RBP]
  LOOP	ac_lp
  return c;
}

U0 AsmInFun()
{
  "Locals:%d\n",AsmLocals(5,7);
  "Loop:%d %d\n",AsmLoop(1),AsmLoop(10);
  "Goto:%d %d %d\n",AsmGoto(0),AsmGoto(3),AsmGoto(-2);
  "Goto2:%d %d\n",AsmGoto2(2),AsmGoto2(9);
  "One:%d\n",AsmOne(14);
  "Cnt:%d %d\n",AsmCnt(6),AsmCnt(0);
}

AsmInFun;
