//asm code that calls HolyC code: by IMPORT, and through a function pointer in a class
//whose member offsets and size the block reads.
class CAsmJob
{
  I64 cnt;
  I64 (*cb)(I64 i,I64 acc);
  I64 acc;
  U16 step;
};

I64 AsmCbSum(I64 i,I64 acc)
{
  return acc+i;
}

I64 AsmCbMul(I64 i,I64 acc)
{
  return acc*i;
}

U0 AsmLog(I64 v)
{
  "log:%d\n",v;
}

asm {
		IMPORT	AsmLog;
//I64 AsmRun(CAsmJob *j): j->acc=j->cb(i,j->acc) for i=1 to j->cnt in steps of j->step
_ASM_RUN::
		PUSH	RBP
		MOV	RBP,RSP
		PUSH	RSI
		PUSH	RDI
		MOV	RSI,U64 SF_ARG1[RBP]
		MOV	RDI,1
@@05:		CMP	RDI,U64 CAsmJob.cnt[RSI]
		JG	@@10
		PUSH	U64 CAsmJob.acc[RSI]
		PUSH	RDI
		CALL	U64 CAsmJob.cb[RSI]
		MOV	U64 CAsmJob.acc[RSI],RAX
		PUSH	RAX
		CALL	AsmLog
		MOVZX	RAX,U16 CAsmJob.step[RSI]
		ADD	RDI,RAX
		JMP	@@05
@@10:		MOV	RAX,U64 CAsmJob.acc[RSI]
		POP	RDI
		POP	RSI
		POP	RBP
		RET1	8
//I64 AsmSize()
_ASM_SIZE::
		MOV	RAX,sizeof(CAsmJob)*100+offset(CAsmJob.step)
		RET
}

_extern _ASM_RUN I64 AsmRun(CAsmJob *j);
_extern _ASM_SIZE I64 AsmSize();

U0 AsmCall()
{
  CAsmJob j;
  j.cnt=5;
  j.cb=&AsmCbSum;
  j.acc=0;
  j.step=1;
  "Sum:%d\n",AsmRun(&j);
  j.cnt=7;
  j.cb=&AsmCbMul;
  j.acc=1;
  j.step=2;
  "Mul:%d\n",AsmRun(&j);
  "Size:%d\n",AsmSize;
}

AsmCall;
