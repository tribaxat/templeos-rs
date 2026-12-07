//Constructs the Adam sources use that the other programs do not.

//& of a value without an address is the value (Adam/Gr/SpriteSideBar.HC:50).
I64 x=5;
"%d %d %d\n",&7,&(x+3),Bt(&x,&2);

//A pointer to function pointers, as the kernel's ext[] (Adam/Win.HC:157).
I64 G1(I64 a) {return a;}
I64 G2(I64 a) {return a*10;}
I64 (**ep)(I64 a)=CAlloc(4*sizeof(U8 *));
ep[1]=&G1;
ep[2]=&G2;
"%d %d %d\n",ep[1]==&G1,(*ep[2])(3),ep[1](4);

//A cast of an assembler label reads what it labels (Adam/DevInfo.HC:213).
asm {
QLBL::	DU64	1234;
}
"%d\n",*QLBL(U64 *);
