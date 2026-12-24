; The byte order mark is a symbol, and not the start of a fact.
(defrule run
  =>
  (printout t "before" crlf)
  (assert-string "﻿(a 1)")
  (printout t "after" crlf))
(defrule never (a ?) => (printout t "a" crlf))
