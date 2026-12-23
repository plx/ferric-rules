;; A rejected deffunction does not keep the template it names in use, so only
;; the deffunction is an error and the template is replaced.
;; Level: interaction
;; Covers: deffunction, deftemplate, source-order, compile-time-validation
(deftemplate item (slot old))
(deffunction f () (missing) (assert (item (old 1))))
(deftemplate item (slot new))
(deffacts d (item (new 2)))
(defrule r (item (new ?n)) => (printout t "new=" ?n crlf))
