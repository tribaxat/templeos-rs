//Initialisers of globals, static locals and locals.
I64 g1=5,g2=g1*2;
I64 arr[4]={1,2,3,4};
U8 str[6]="hello";
U8 str2[10]="hi";
class CInit
{
  I64 a;
  U8 b;
  I16 c[2];
};
CInit ci={1,2,{3,4}};
CInit cis[2]={{1,2,{3,4}},{5,6,{7,8}}};
U8 *ptrs[2]={"ab","cd"};
"%d %d %d %d\n",g1,g2,sizeof(arr),arr[3];
"%s %d %s\n",str,sizeof(str),str2;
"%d %d %d %d %d\n",ci.a,ci.b,ci.c[0],ci.c[1],sizeof(CInit);
"%d %d %d\n",cis[1].a,cis[1].c[1],cis[0].b;
"%s%s\n",ptrs[0],ptrs[1];
I64 F()
{
  static I64 tab[3]={7,8,9};
  return tab[1];
}
I64 G(I64 x)
{
  I64 y=x*2,z=y+1;
  return z;
}
"%d %d\n",F,G(10);
I64 m[2][3]={{1,2,3},{4,5,6}};
"%d %d\n",m[1][0],m[0][2];
