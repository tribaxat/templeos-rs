//The four queue operations.
class CItem
{
  CItem *next,*last;
  I64 v;
};
CItem head,a,b,c,*it;
QueInit(&head);
a.v=1; b.v=2; c.v=3;
QueIns(&a,&head);
QueIns(&b,&a);
QueInsRev(&c,&head);
for (it=head.next;it!=&head;it=it->next)
  "%d ",it->v;
'\n';
QueRem(&b);
for (it=head.last;it!=&head;it=it->last)
  "%d ",it->v;
'\n';
