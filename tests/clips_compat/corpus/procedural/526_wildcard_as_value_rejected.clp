; `?1` is the wildcard `?` and the integer 1, and a wildcard is no value.
(defrule bad
  =>
  (printout t ?1 crlf))
