; This is reported before the unbound `?y`.
(defrule bad
  (a ?x&$?y)
  =>
  (printout t "bad" crlf))
