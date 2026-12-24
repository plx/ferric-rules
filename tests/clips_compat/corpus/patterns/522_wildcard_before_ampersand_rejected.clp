; A wildcard cannot be connected with `&`.
(defrule bad
  (u ?&~1)
  =>
  (printout t "bad" crlf))
