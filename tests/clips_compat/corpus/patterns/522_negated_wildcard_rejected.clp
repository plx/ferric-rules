; A wildcard cannot be negated.
(defrule bad
  (u ~?)
  =>
  (printout t "bad" crlf))
