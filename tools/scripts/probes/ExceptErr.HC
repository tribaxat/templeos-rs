//An error inside PrsExpression with no parse stack prints a second LexExcept line,
//"Compiler Parse Error at" (Compiler/PrsExp.HC:286-288), and counts twice in
//error_cnt (CExcept.HC:90). Each line: error_cnt after ExeCmdLine, LexExpression and
//Lex on a CCmpCtrl of their own.
I64 EeRun(U8 *src,I64 how)
{
  I64 res;
  CCmpCtrl *cc=CmpCtrlNew(src,CCF_DONT_FREE_BUF);
  try {
    Lex(cc);
    if (how==0) ExeCmdLine(cc);
    else if (how==1) LexExpression(cc);
  } catch
    Fs->catch_except=TRUE;
  res=cc->error_cnt;
  CmpCtrlDel(cc);
  return res;
}
"excepterr:%d %d %d %d %d\n",EeRun("1+;",0),EeRun("I64 ( ;",0),EeRun("1+",1),
      EeRun("#if 1+\n#endif\n",2),EeRun("2;",0);
//The token printed is where the parser stopped: "]" on both lines, on the line of the =.
"excepterr2:%d\n",EeRun("U0 EeF() {\nI64 b[\n]\n=\n{};\n}\n",0);
