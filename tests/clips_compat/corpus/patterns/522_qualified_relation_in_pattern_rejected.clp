; The relation of a pattern has no module either.
(defrule bad
  (not (MAIN::item ?x))
  =>
  (printout t "bad" crlf))
