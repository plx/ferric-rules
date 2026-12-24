; A return value counts as what its function returns.
(defrule bad
  (a $?x&=(+ 1 2))
  =>
  (printout t "bad" crlf))
