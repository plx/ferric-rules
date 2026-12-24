; The operand of `test` is a function call.
(defrule bad
  (test TRUE)
  =>
  (printout t "bad" crlf))
