; A variable is no operand of `test`, also under `not`.
(defrule bad
  (go ?x) (not (test ?x))
  =>
  (printout t "bad" crlf))
