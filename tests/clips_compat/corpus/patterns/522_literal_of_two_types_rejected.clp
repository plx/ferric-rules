; The integer 1 is not the float 1.0.
(defrule bad
  (not (r 1&1.0))
  =>
  (printout t "bad" crlf))
