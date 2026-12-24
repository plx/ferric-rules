(deftemplate item (slot n))
(defrule r (x ?y&:(if FALSE then (assert (item (nosuch ?y))) else TRUE)) => (printout t "unexpected" crlf))
