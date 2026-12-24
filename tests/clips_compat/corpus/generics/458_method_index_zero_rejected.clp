;; An explicit defmethod index must be at least 1.
;; Level: boundary
;; Covers: defmethod, explicit-index
(defgeneric pick)
(defmethod pick 0 ((?x INTEGER)) integer)
(defrule r => (printout t "rule" crlf))
