//Demo/LastClass.HC with three edits: no address printed (no_warn d instead),
//and no PressAKey, ClassRepD or ClassRep.
U0 StructName(U8 *d,U8 *class_name=lastclass)
{//lastclass is the prev fun arg's class as a string.
  no_warn d;
  "is a \"%s\".\n",class_name;
}

class Student
{
  Student *next;
  I64 age;
  U8 name[32];
} a;

class School
{
  U8 name[32];
  Student *students;
} s;

I64 i;

StructName(Fs);
StructName(&a);
StructName(&s);
StructName(&i);
