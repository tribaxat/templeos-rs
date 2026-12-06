//Arrays: two dimensions, rows as pointers, array arguments, local arrays.
I64 a[3][4],i,j;
for (i=0;i<3;i++)
  for (j=0;j<4;j++)
    a[i][j]=i*10+j;
"%d %d %d\n",a[1][2],a[2][3],sizeof(a);
I64 *p=a[1];
"%d %d %d\n",p[0],p[5],&a[1][1]-&a[0][0];
U8 s[10];
s[0]='h'; s[1]='i'; s[2]=0;
"%s %d\n",s,sizeof(s);
U0 F(I64 *arr)
{
  "%d %d\n",arr[1],arr[-1];
}
F(a[2]);
U0 G()
{
  I64 loc[5],k;
  for (k=0;k<5;k++)
    loc[k]=k*k;
  "%d %d\n",loc[4],loc[2];
}
G;
U16 w[4];
w[3]=-1;
w[2]=7;
"%d %d\n",w[3],w[2];
I64 idx=2;
"%d\n",a[idx-1][idx+1];
