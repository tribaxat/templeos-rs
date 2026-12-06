//Demo/GlblVars.HC with four edits: the arrays sized [3], since 5.03 fails on an
//initialised [] array with "Missing ';'"; a call to Dyn instead of tS for the
//dynamic value; no D() dumps, which print addresses; and each name printed.

//Demonstrates dynamic initialization of vars.
//Static vars are, essentually, global vars.

I64 dyn=4;
I64 Dyn()
{
  return dyn++;
}

class Test
{
  I32 time;
  U8 name[8];
};

Test g1[3]={
  {10,"Name1"},
  {Dyn*100,"Name2"}, //Dynamic initialization
  {30,"Name3"}
};

"Time 1:%d %s %d\n",g1[1].time,g1[2].name,sizeof(g1);

U0 Main1()
{
  static Test s1[3]={
  {10,"Static1"},
	{Dyn*100,"Static2"}, //Dynamic initialization
	{30,"Static3"}
  };
  "Time 2:%d %s\n",s1[1].time,s1[0].name;
}

Main1;

#ifjit
#exe {Option(OPTf_GLBLS_ON_DATA_HEAP,ON);};

Test g2[3]={
  {10,"name1"},
  {Dyn*100,"name2"}, //No dynamic initialization--cvted to const
  {30,"name3"}
};

"Time 3:%d %s\n",g2[1].time,g2[1].name;

U0 Main2()
{
  static Test s2[3]={
  {10,"static1"},
	{Dyn*100,"static2"}, //No dynamic initialization--cvted to const
	{30,"static3"}
  };
  "Time 4:%d %s\n",s2[1].time,s2[2].name;
}

Main2;

#exe {Option(OPTf_GLBLS_ON_DATA_HEAP,ON);};
#endif

'\n';
