//Print codes on strings and characters: %s, %c, %C, %z, %Q, %q.
"[%s][%8s][%-8s][%3ts]\n","abc","abc","abc","abcdef";
"[%s]\n",NULL;
"[%c][%c][%C][%5c][%-5c]\n",'a','ab','abc','x','y';
"[%h3c][%h*c][%h0c]\n",'z',2,'w','v';
"[%z][%z][%z][%z]\n",0,"zero\0one\0two\0",2,"zero\0one\0two\0",1,"a\0@alias\0b\0",5,"a\0b\0";
"[%Q][%Q]\n","a\"b\\c\td","100%";
"[%/Q][%q][%/q]\n","100%","a\\nb\\x41","x%%y";
"[%10Q][%-10q]\n","ab","c\\td";
