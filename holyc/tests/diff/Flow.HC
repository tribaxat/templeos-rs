//if, while, do, for, goto and break.
U0 Loops()
{
  I64 i,j,n=0;
  for (i=0;i<5;i++) {
    if (i==1)
      "one ";
    else if (i&1)
      "odd ";
    else
      "even ";
  }
  '\n';
  i=0;
  while (TRUE) {
    if (++i>=4)
      break;
    "%d ",i;
  }
  do "%d ",i--;
  while (i>0);
  '\n';
  for (i=0;i<3;i++)
    for (j=0;j<3;j++) {
      if (j==2)
	break;
      n+=i*10+j;
    }
  "%d\n",n;
  i=0;
again:
  i++;
  if (i<5)
    goto again;
  "%d\n",i;
  for (i=10;TRUE;i--)
    if (i<7)
      break;
  "%d\n",i;
}
Loops;
