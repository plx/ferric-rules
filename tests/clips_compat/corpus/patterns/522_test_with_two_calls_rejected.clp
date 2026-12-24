; A `test` has one operand.
(defrule bad
  (test (eq 1 1) (eq 1 2))
  =>
  (printout t "bad" crlf))
