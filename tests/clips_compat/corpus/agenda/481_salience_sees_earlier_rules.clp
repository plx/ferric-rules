;; Each salience expression sees the rules defined before its own.
;; Level: interaction
;; Covers: salience, salience-expression, get-defrule-list, source-order
(defrule one => (printout t one crlf))
(defrule two (declare (salience (length$ (get-defrule-list)))) => (printout t two crlf))
(defrule three (declare (salience (length$ (get-defrule-list)))) => (printout t three crlf))
