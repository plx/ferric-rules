; A return value counts as what its function returns.
(deftemplate item (multislot tags))
(defrule bad
  (item (tags a ?x&=(create$ 1)))
  =>
  (printout t "bad" crlf))
