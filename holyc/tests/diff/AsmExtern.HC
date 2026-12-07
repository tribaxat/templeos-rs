//Functions written in a global asm{} block and bound with _extern: arguments, a data
//table, RIP-relative operands, a class member, a global variable, calls to HolyC code
//and to a kernel function.
class CAsmPt
{
  I64 x;
  I32 y;
  U8 tag[4];
};

I64 asm_k=1000;

I64 AsmTwice(I64 a)
{
  return 2*a;
}

asm {
ASM_TBL:	DU8	3,1,4,1,5,9,2,6;
ASM_W:		DU16	0x1234,-2;
ASM_Q:		DU64	0x1122334455667788;
ASM_STR:	DU8	"asm",0;
		ALIGN	8,0x90
//I64 AsmAdd(I64 a,I64 b)
_ASM_ADD::
		PUSH	RBP
		MOV	RBP,RSP
		MOV	RAX,U64 SF_ARG1[RBP]
		ADD	RAX,U64 SF_ARG2[RBP]
		POP	RBP
		RET1	16
//I64 AsmSum(I64 n): the sum of the first n bytes of the table
_ASM_SUM::
		PUSH	RBP
		MOV	RBP,RSP
		PUSH	RSI
		LEA	RSI,U64 [ASM_TBL]
		MOV	RCX,U64 SF_ARG1[RBP]
		XOR	RAX,RAX
		XOR	RDX,RDX
@@05:		MOV	DL,U8 [RSI]
		ADD	RAX,RDX
		INC	RSI
		LOOP	@@05
		POP	RSI
		POP	RBP
		RET1	8
//I64 AsmPt(CAsmPt *p): AsmTwice(p->x+p->y*asm_k)+p->tag[1]
_ASM_PT::
		PUSH	RBP
		MOV	RBP,RSP
		MOV	RBX,U64 SF_ARG1[RBP]
		MOVSXD	RAX,U32 CAsmPt.y[RBX]
		IMUL	U64 [&asm_k]
		ADD	RAX,U64 CAsmPt.x[RBX]
		PUSH	RAX
		CALL	&AsmTwice
		MOV	RBX,U64 SF_ARG1[RBP]
		MOVZX	RCX,U8 CAsmPt.tag+1[RBX]
		ADD	RAX,RCX
		POP	RBP
		RET1	8
//I64 AsmData(I64 i)
_ASM_DATA::
		PUSH	RBP
		MOV	RBP,RSP
		MOV	RAX,U64 SF_ARG1[RBP]
		TEST	RAX,RAX
		JNZ	@@10
		MOVZX	RAX,U16 [ASM_W]
		JMP	@@20
@@10:		CMP	RAX,1
		JNE	@@15
		MOVSX	RAX,U16 [ASM_W+2]
		JMP	@@20
@@15:		MOV	RAX,U64 [ASM_Q]
@@20:		POP	RBP
		RET1	8
//I64 AsmCmp(U8 *st): StrCmp(st,"asm")
_ASM_CMP::
		PUSH	RBP
		MOV	RBP,RSP
		LEA	RAX,U64 [ASM_STR]
		PUSH	RAX
		PUSH	U64 SF_ARG1[RBP]
		CALL	&StrCmp
		POP	RBP
		RET1	8
ASM_END::
}

_extern _ASM_ADD I64 AsmAdd(I64 a,I64 b);
_extern _ASM_SUM I64 AsmSum(I64 n);
_extern _ASM_PT I64 AsmPt(CAsmPt *p);
_extern _ASM_DATA I64 AsmData(I64 i);
_extern _ASM_CMP I64 AsmCmp(U8 *st);

U0 AsmExtern()
{
  CAsmPt p;
  I64 i;
  p.x=7;
  p.y=-3;
  p.tag[1]=50;
  "Add:%d %d\n",AsmAdd(3,4),AsmAdd(-10,1<<40);
  for (i=1;i<=8;i++)
    "Sum(%d)=%d\n",i,AsmSum(i);
  "Pt:%d\n",AsmPt(&p);
  asm_k=10;
  "Pt:%d\n",AsmPt(&p);
  "Data:%X %d %X\n",AsmData(0),AsmData(1),AsmData(2);
  "Cmp:%d %d %d\n",AsmCmp("asm"),AsmCmp("ask"),AsmCmp("asz");
  "Size:%d\n",ASM_END-_ASM_ADD;
}

AsmExtern;
