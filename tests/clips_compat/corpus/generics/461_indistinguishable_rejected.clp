;; A method can't be given a second index.
;; Level: boundary
;; Covers: defmethod, explicit indices
(defmethod g 1 ((?x INTEGER)) one)
(defmethod g 2 ((?y INTEGER)) two)
