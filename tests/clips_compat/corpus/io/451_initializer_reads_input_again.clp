; The initializer reads one line at load and the next at the reset.
(defglobal ?*first* = (read))
(defrule ask =>
  (printout t "first=" ?*first* ";n=" (read) ";line=[" (readline)
    "];last=[" (readline) "];eof=" (read) crlf))
