; A deftemplate or relation that only a salience expression names is in use.
(deftemplate item (slot a))
(deftemplate free (slot a))
(defrule r (declare (salience (length$ (find-all-facts ((?i item)) TRUE)))) =>)
(defrule o (declare (salience (if (any-factp ((?i item)) TRUE) then (assert (ordered 1)) else 0))) =>)
(defrule go (declare (salience -1)) =>
  (printout t (build "(deftemplate item (slot b))") crlf)
  (printout t (build "(deftemplate ordered (slot b))") (build "(deftemplate free (slot b))") crlf)
  (printout t (deftemplate-slot-names item) (deftemplate-slot-names free) crlf)
  (undefrule r)
  (undefrule o)
  (printout t (build "(deftemplate item (slot b))") (build "(deftemplate ordered (slot b))") crlf)
  (printout t (deftemplate-slot-names item) (deftemplate-slot-names ordered) crlf))
