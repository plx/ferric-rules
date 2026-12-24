; A wildcard cannot be an alternative.
(defrule bad
  (u ?|6)
  =>
  (printout t "bad" crlf))
