; A top-level command can copy a fact that it has retracted.
(deftemplate item (slot n))
(deffacts d (item (n 1)))
(defrule show (item (n ?n)) => (printout t "item " ?n crlf))
