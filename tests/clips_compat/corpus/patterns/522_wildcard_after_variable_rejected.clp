; A wildcard cannot follow a connective.
(defrule bad
  (u ?x&?)
  =>
  (printout t "bad" crlf))
