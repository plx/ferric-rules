; Neither can a multifield wildcard, in a slot as in an ordered pattern.
(deftemplate item (multislot tags))
(defrule bad
  (item (tags a ~$?))
  =>
  (printout t "bad" crlf))
